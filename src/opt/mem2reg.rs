use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, Block, BlockPosition, BlockState, ControlFlowGraph, DataflowAnalysis, Function, Inst,
    InstPosition, LoadSource, Object, Operand, PhiIncoming, Program, Terminator, VirtualReg,
    analyze_dataflow, build_cfg,
};

pub(super) fn promote_memory_to_registers(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let promotable = promotable_objects(function);
        if promotable.is_empty() {
            continue;
        }

        let cfg = build_cfg(function).expect("mem2reg requires a valid CFG");
        let dominators = compute_dominators(function.blocks.len(), &cfg);
        let idoms = compute_immediate_dominators(&dominators);
        let dom_tree = build_dominator_tree(&idoms);
        let frontier = compute_dominance_frontier(function.blocks.len(), &cfg, &idoms);
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(|reg| reg.index())
            .max()
            .map_or(1, |max| max + 1);
        let phi_blocks = insert_promotion_phis(function, &promotable, &frontier, &mut next_reg);

        let mut replacements = HashMap::new();
        if !function.blocks.is_empty() {
            rename_block(
                BlockPosition(0),
                function,
                &cfg,
                &dom_tree,
                &phi_blocks,
                &promotable
                    .iter()
                    .map(|promotion| promotion.object.clone())
                    .collect(),
                HashMap::new(),
                &mut replacements,
            );
        }
        replace_function_uses(function, &replacements);
        changed = true;
    }

    changed
}

#[derive(Clone, Debug)]
struct Promotion {
    object: Object,
    def_blocks: HashSet<BlockPosition>,
    live_in: HashSet<BlockPosition>,
}

#[derive(Clone, Debug, Default)]
struct ObjectUse {
    has_load: bool,
    has_def: bool,
    escaped: bool,
    invalid: bool,
}

fn promotable_objects(function: &Function) -> Vec<Promotion> {
    let mut uses = function
        .objects
        .iter()
        .cloned()
        .map(|object| (object, ObjectUse::default()))
        .collect::<HashMap<_, _>>();
    let mut def_blocks = function
        .objects
        .iter()
        .cloned()
        .map(|object| (object, HashSet::new()))
        .collect::<HashMap<_, _>>();

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_position = BlockPosition(block_index);
        for inst in &block.insts {
            match inst {
                Inst::Load {
                    src: LoadSource::Address(Address::Object(object)),
                    ..
                } => {
                    if let Some(usage) = uses.get_mut(object) {
                        usage.has_load = true;
                    }
                }
                Inst::Store {
                    dst: Address::Object(object),
                    ..
                } => {
                    if let Some(usage) = uses.get_mut(object) {
                        usage.has_def = true;
                    }
                    if let Some(blocks) = def_blocks.get_mut(object) {
                        blocks.insert(block_position);
                    }
                }
                Inst::Zero {
                    dst: Address::Object(object),
                    size,
                } => {
                    if let Some(usage) = uses.get_mut(object) {
                        usage.has_def = true;
                        usage.invalid |= *size != 4;
                    }
                    if *size == 4 {
                        if let Some(blocks) = def_blocks.get_mut(object) {
                            blocks.insert(block_position);
                        }
                    }
                }
                Inst::AddrOf { src, .. } => {
                    if let Some(usage) = uses.get_mut(src) {
                        usage.escaped = true;
                    }
                }
                Inst::Phi { .. }
                | Inst::Move { .. }
                | Inst::Load { .. }
                | Inst::Store { .. }
                | Inst::Zero { .. }
                | Inst::Binary { .. }
                | Inst::Call { .. } => {}
            }
        }
    }

    let mut promotions = Vec::new();
    for object in &function.objects {
        let usage = uses
            .get(object)
            .expect("object usage should exist for every function object");
        if object.size != 4 || usage.escaped || usage.invalid || !usage.has_def {
            continue;
        }
        if usage.has_load && !all_loads_definitely_assigned(function, object) {
            continue;
        }
        promotions.push(Promotion {
            object: object.clone(),
            def_blocks: def_blocks
                .remove(object)
                .expect("definition blocks should exist for every function object"),
            live_in: live_in_blocks(function, object),
        });
    }
    promotions.sort_by_key(|promotion| promotion.object.id);
    promotions
}

fn all_loads_definitely_assigned(function: &Function, object: &Object) -> bool {
    let dataflow = analyze_dataflow(function, AssignedAnalysis { object })
        .expect("definite-assignment analysis requires a valid CFG");
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            if is_direct_object_load(inst, object)
                && !dataflow
                    .insts
                    .get(&InstPosition(block_index, inst_index))
                    .copied()
                    .unwrap_or_default()
            {
                return false;
            }
        }
    }
    true
}

struct AssignedAnalysis<'a> {
    object: &'a Object,
}

impl DataflowAnalysis for AssignedAnalysis<'_> {
    type State = bool;
    type Inst = bool;

    fn merge_predecessors(&self, _block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| lhs && rhs)
            .unwrap_or_default()
    }

    fn analyze_block(
        &self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut assigned = input;
        let mut insts = Vec::with_capacity(block.insts.len());
        for inst in &block.insts {
            insts.push(assigned);
            if is_direct_object_def(inst, self.object) {
                assigned = true;
            }
        }

        (
            BlockState {
                input,
                output: assigned,
            },
            insts,
        )
    }
}

fn live_in_blocks(function: &Function, object: &Object) -> HashSet<BlockPosition> {
    let dataflow = analyze_dataflow(function, ObjectLivenessAnalysis { object })
        .expect("object liveness analysis requires a valid CFG");
    dataflow
        .blocks
        .into_iter()
        .filter_map(|(position, state)| state.input.then_some(position))
        .collect()
}

struct ObjectLivenessAnalysis<'a> {
    object: &'a Object,
}

impl DataflowAnalysis for ObjectLivenessAnalysis<'_> {
    type State = bool;
    type Inst = ();

    fn merge_successors(&self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        successors.into_iter().any(|live| live)
    }

    fn analyze_block(
        &self,
        block: &Block,
        _input: Self::State,
        output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut live = output;
        for inst in block.insts.iter().rev() {
            if is_direct_object_def(inst, self.object) {
                live = false;
            }
            if is_direct_object_load(inst, self.object) {
                live = true;
            }
        }

        (
            BlockState {
                input: live,
                output,
            },
            vec![(); block.insts.len()],
        )
    }
}

fn compute_dominators(block_count: usize, cfg: &ControlFlowGraph) -> Vec<HashSet<BlockPosition>> {
    let all_blocks = (0..block_count).map(BlockPosition).collect::<HashSet<_>>();
    let mut dominators = vec![all_blocks; block_count];
    if block_count == 0 {
        return dominators;
    }
    dominators[0] = HashSet::from([BlockPosition(0)]);

    loop {
        let mut changed = false;
        for block_index in 1..block_count {
            let block_position = BlockPosition(block_index);
            let predecessors = &cfg.predecessors[&block_position];
            let mut new_dominators = if predecessors.is_empty() {
                HashSet::new()
            } else {
                predecessors
                    .iter()
                    .map(|predecessor| dominators[predecessor.0].clone())
                    .reduce(|lhs, rhs| lhs.intersection(&rhs).copied().collect())
                    .unwrap_or_default()
            };
            new_dominators.insert(block_position);
            if dominators[block_index] != new_dominators {
                dominators[block_index] = new_dominators;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    dominators
}

fn compute_immediate_dominators(
    dominators: &[HashSet<BlockPosition>],
) -> Vec<Option<BlockPosition>> {
    let mut idoms = vec![None; dominators.len()];
    for block_index in 1..dominators.len() {
        let block_position = BlockPosition(block_index);
        let candidates = dominators[block_index]
            .iter()
            .copied()
            .filter(|candidate| *candidate != block_position)
            .collect::<Vec<_>>();
        idoms[block_index] = candidates.iter().copied().find(|candidate| {
            candidates
                .iter()
                .all(|other| other == candidate || dominators[candidate.0].contains(other))
        });
    }
    idoms
}

fn build_dominator_tree(idoms: &[Option<BlockPosition>]) -> Vec<Vec<BlockPosition>> {
    let mut tree = vec![Vec::new(); idoms.len()];
    for (block_index, idom) in idoms.iter().enumerate().skip(1) {
        if let Some(idom) = idom {
            tree[idom.0].push(BlockPosition(block_index));
        }
    }
    tree
}

fn compute_dominance_frontier(
    block_count: usize,
    cfg: &ControlFlowGraph,
    idoms: &[Option<BlockPosition>],
) -> Vec<HashSet<BlockPosition>> {
    let mut frontier = vec![HashSet::new(); block_count];

    for block_index in 0..block_count {
        let block_position = BlockPosition(block_index);
        let predecessors = &cfg.predecessors[&block_position];
        if predecessors.len() < 2 {
            continue;
        }
        for predecessor in predecessors {
            let mut runner = Some(*predecessor);
            while let Some(runner_position) = runner {
                if Some(runner_position) == idoms[block_index] {
                    break;
                }
                frontier[runner_position.0].insert(block_position);
                runner = idoms[runner_position.0];
            }
        }
    }

    frontier
}

fn insert_promotion_phis(
    function: &mut Function,
    promotions: &[Promotion],
    frontier: &[HashSet<BlockPosition>],
    next_reg: &mut u32,
) -> HashMap<BlockPosition, Vec<(Object, VirtualReg)>> {
    let mut by_block = HashMap::<BlockPosition, Vec<(Object, VirtualReg)>>::new();

    for promotion in promotions {
        if promotion.live_in.is_empty() {
            continue;
        }

        let mut worklist = promotion.def_blocks.iter().copied().collect::<Vec<_>>();
        let mut placed = HashSet::new();
        while let Some(block_position) = worklist.pop() {
            for frontier_block in &frontier[block_position.0] {
                if !promotion.live_in.contains(frontier_block) || !placed.insert(*frontier_block) {
                    continue;
                }
                let dst = VirtualReg(*next_reg);
                *next_reg += 1;
                by_block
                    .entry(*frontier_block)
                    .or_default()
                    .push((promotion.object.clone(), dst));
                if !promotion.def_blocks.contains(frontier_block) {
                    worklist.push(*frontier_block);
                }
            }
        }
    }

    for phis in by_block.values_mut() {
        phis.sort_by_key(|(object, _)| object.id);
    }
    for (block_index, phis) in &by_block {
        let new_phis = phis
            .iter()
            .map(|(_, dst)| Inst::Phi {
                dst: *dst,
                incoming: Vec::new(),
            })
            .collect::<Vec<_>>();
        function.blocks[block_index.0].insts.splice(0..0, new_phis);
    }

    by_block
}

fn rename_block(
    block_position: BlockPosition,
    function: &mut Function,
    cfg: &ControlFlowGraph,
    dom_tree: &[Vec<BlockPosition>],
    phi_blocks: &HashMap<BlockPosition, Vec<(Object, VirtualReg)>>,
    promoted: &HashSet<Object>,
    mut current: HashMap<Object, Operand>,
    replacements: &mut HashMap<VirtualReg, Operand>,
) {
    if let Some(phis) = phi_blocks.get(&block_position) {
        for (object, reg) in phis {
            current.insert(object.clone(), Operand::Reg(*reg));
        }
    }

    let old_insts = std::mem::take(&mut function.blocks[block_position.0].insts);
    let mut new_insts = Vec::with_capacity(old_insts.len());
    for inst in old_insts {
        match inst {
            Inst::Load {
                dst,
                src: LoadSource::Address(Address::Object(object)),
            } if promoted.contains(&object) => {
                if let Some(value) = current.get(&object).cloned() {
                    replacements.insert(dst, canonical_operand(value, replacements));
                } else {
                    new_insts.push(Inst::Load {
                        dst,
                        src: LoadSource::Address(Address::Object(object)),
                    });
                }
            }
            Inst::Store {
                dst: Address::Object(object),
                src,
            } if promoted.contains(&object) => {
                current.insert(object, canonical_operand(src, replacements));
            }
            Inst::Zero {
                dst: Address::Object(object),
                size: 4,
            } if promoted.contains(&object) => {
                current.insert(object, Operand::Imm(0));
            }
            inst => new_insts.push(inst),
        }
    }
    function.blocks[block_position.0].insts = new_insts;

    let block_label = function.blocks[block_position.0].label.clone();
    for successor in &cfg.successors[&block_position] {
        let Some(phis) = phi_blocks.get(successor) else {
            continue;
        };
        for (object, reg) in phis {
            let Some(value) = current
                .get(object)
                .cloned()
                .map(|value| canonical_operand(value, replacements))
            else {
                continue;
            };
            add_phi_incoming(
                &mut function.blocks[successor.0],
                *reg,
                block_label.clone(),
                value,
            );
        }
    }

    for child in &dom_tree[block_position.0] {
        rename_block(
            *child,
            function,
            cfg,
            dom_tree,
            phi_blocks,
            promoted,
            current.clone(),
            replacements,
        );
    }
}

fn add_phi_incoming(block: &mut Block, dst: VirtualReg, pred: String, value: Operand) {
    for inst in &mut block.insts {
        let Inst::Phi {
            dst: phi_dst,
            incoming,
        } = inst
        else {
            continue;
        };
        if *phi_dst == dst {
            incoming.push(PhiIncoming { pred, value });
            return;
        }
    }
}

fn replace_function_uses(function: &mut Function, replacements: &HashMap<VirtualReg, Operand>) {
    for block in &mut function.blocks {
        for inst in &mut block.insts {
            replace_inst_uses(inst, replacements);
        }
        if let Some(terminator) = &mut block.terminator {
            replace_terminator_uses(terminator, replacements);
        }
    }
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, Operand>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for incoming in incoming {
                replace_operand(&mut incoming.value, replacements);
            }
        }
        Inst::Move { dst, src } => {
            let mut operand = Operand::Reg(*src);
            replace_operand(&mut operand, replacements);
            match operand {
                Operand::Reg(reg) => *src = reg,
                Operand::Imm(value) => {
                    *inst = Inst::Load {
                        dst: *dst,
                        src: LoadSource::Imm(value),
                    };
                }
            }
        }
        Inst::Load {
            src: LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } | Inst::AddrOf { .. } => {}
        Inst::Store { dst, src } => {
            replace_address(dst, replacements);
            replace_operand(src, replacements);
        }
        Inst::Zero { dst, .. } => replace_address(dst, replacements),
        Inst::Binary { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
        }
        Inst::Call { args, .. } => {
            for arg in args {
                replace_operand(arg, replacements);
            }
        }
    }
}

fn replace_terminator_uses(
    terminator: &mut Terminator,
    replacements: &HashMap<VirtualReg, Operand>,
) {
    match terminator {
        Terminator::Branch { cond, .. } => replace_operand(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, Operand>) {
    if let Address::Mem(mem) = address {
        let operand = canonical_operand(Operand::Reg(mem.base), replacements);
        if let Operand::Reg(reg) = operand {
            mem.base = reg;
        }
    }
}

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, Operand>) {
    *operand = canonical_operand(operand.clone(), replacements);
}

fn canonical_operand(mut operand: Operand, replacements: &HashMap<VirtualReg, Operand>) -> Operand {
    let mut seen = HashSet::new();
    while let Operand::Reg(reg) = operand {
        if !seen.insert(reg) {
            return Operand::Reg(reg);
        }
        let Some(replacement) = replacements.get(&reg) else {
            return Operand::Reg(reg);
        };
        operand = replacement.clone();
    }
    operand
}

fn is_direct_object_load(inst: &Inst, object: &Object) -> bool {
    matches!(
        inst,
        Inst::Load {
            src: LoadSource::Address(Address::Object(src)),
            ..
        } if src == object
    )
}

fn is_direct_object_def(inst: &Inst, object: &Object) -> bool {
    matches!(
        inst,
        Inst::Store {
            dst: Address::Object(dst),
            ..
        } | Inst::Zero {
            dst: Address::Object(dst),
            size: 4,
        } if dst == object
    )
}
