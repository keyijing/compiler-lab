use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, Block, BlockPosition, BlockState, BranchCond, DataflowAnalysis, Function,
    Inst, InstPosition, LoadSource, Object, Operand, PhiIncoming, Program, Terminator, VirtualReg,
    analyze_dataflow, build_cfg,
};

pub(super) fn eliminate_common_expressions(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;
    for function in &mut program.functions {
        let facts = analyze_function_values(function, &pure_functions);
        let (replacements, merge_phis) = find_value_replacements(function, &facts);
        changed |= apply_cse_rewrite(function, &replacements, &merge_phis);
    }
    changed
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ValueKey {
    Reg(VirtualReg),
    Imm(i32),
    Label(String),
    AddrOf(Object),
    Binary {
        op: BinaryOp,
        lhs: ValueId,
        rhs: ValueId,
    },
    Call {
        callee: String,
        args: Vec<ValueId>,
    },
}

type ValueId = usize;

#[derive(Clone, Debug, Default)]
struct ValueInterner {
    values: Vec<ValueKey>,
    ids: HashMap<ValueKey, ValueId>,
}

impl ValueInterner {
    fn intern(&mut self, value: ValueKey) -> ValueId {
        if let Some(id) = self.ids.get(&value) {
            return *id;
        }

        let id = self.values.len();
        self.values.push(value.clone());
        self.ids.insert(value, id);
        id
    }
}

#[derive(Clone, Copy, Debug)]
struct InstValue {
    dst: VirtualReg,
    value: ValueId,
}

struct FunctionValueFacts {
    predecessor_labels: HashMap<String, Vec<String>>,
    inst_values: HashMap<String, Vec<Option<InstValue>>>,
    values: ValueInterner,
    next_reg: u32,
}

#[derive(Default)]
struct ValueInfo {
    blocks: HashSet<String>,
    entry_phi_blocks: HashSet<String>,
    has_candidate: bool,
}

fn analyze_function_values(
    function: &Function,
    pure_functions: &HashSet<String>,
) -> FunctionValueFacts {
    let cfg = build_cfg(function).expect("common subexpression elimination requires a valid CFG");
    let predecessor_labels = cfg
        .predecessors
        .iter()
        .map(|(block, predecessors)| {
            (
                function.blocks[block.0].label.clone(),
                predecessors
                    .iter()
                    .map(|predecessor| function.blocks[predecessor.0].label.clone())
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<HashMap<_, _>>();
    let next_reg = function
        .virtual_regs()
        .into_iter()
        .map(|reg| reg.index())
        .max()
        .map_or(1, |max| max + 1);

    let mut analysis = CseAnalysis {
        pure_functions,
        values: ValueInterner::default(),
    };
    let dataflow = analyze_dataflow(function, &mut analysis)
        .expect("common subexpression elimination requires a valid CFG");
    let mut values = analysis.values.clone();
    let inst_values = function
        .blocks
        .iter()
        .enumerate()
        .map(|(block_index, block)| {
            let block_inst_values = block
                .insts
                .iter()
                .enumerate()
                .map(|(inst_index, inst)| {
                    let position = InstPosition(block_index, inst_index);
                    inst_value(
                        inst,
                        &dataflow.insts[&position],
                        pure_functions,
                        &mut values,
                    )
                })
                .collect::<Vec<_>>();
            (block.label.clone(), block_inst_values)
        })
        .collect::<HashMap<_, _>>();

    FunctionValueFacts {
        predecessor_labels,
        inst_values,
        values,
        next_reg,
    }
}

fn find_value_replacements(
    function: &Function,
    facts: &FunctionValueFacts,
) -> (HashMap<VirtualReg, VirtualReg>, Vec<MergePhi>) {
    let mut replacements = HashMap::new();
    let mut pending_phis = HashMap::new();
    let mut next_reg = facts.next_reg;

    for value in 0..facts.values.values.len() {
        let info = collect_value_info(function, facts, value);
        if !info.has_candidate {
            continue;
        }

        let mut availability = ValueAvailabilityAnalysis {
            value,
            value_blocks: &info.blocks,
            entry_phi_blocks: &info.entry_phi_blocks,
            inst_values: &facts.inst_values,
            values: &facts.values,
            pending_phis: std::mem::take(&mut pending_phis),
            next_reg,
        };
        let value_dataflow = analyze_dataflow(function, &mut availability)
            .expect("value availability analysis requires a valid CFG");
        pending_phis = availability.pending_phis;
        next_reg = availability.next_reg;

        collect_value_replacements(
            function,
            facts,
            value,
            &value_dataflow.insts,
            &mut replacements,
        );
    }

    (
        replacements,
        materialize_merge_phis(pending_phis, &facts.predecessor_labels),
    )
}

fn collect_value_info(
    function: &Function,
    facts: &FunctionValueFacts,
    value: ValueId,
) -> ValueInfo {
    let mut info = ValueInfo::default();
    for block in &function.blocks {
        let block_inst_values = &facts.inst_values[&block.label];
        for (inst, inst_value) in block.insts.iter().zip(block_inst_values) {
            let Some(inst_value) = inst_value else {
                continue;
            };
            if inst_value.value != value {
                continue;
            }

            info.blocks.insert(block.label.clone());
            if matches!(inst, Inst::Phi { .. }) {
                info.entry_phi_blocks.insert(block.label.clone());
            } else if !is_register_identity_value(&facts.values, *inst_value) {
                info.has_candidate = true;
            }
        }
    }
    info
}

fn collect_value_replacements(
    function: &Function,
    facts: &FunctionValueFacts,
    value: ValueId,
    leaders: &HashMap<InstPosition, Option<VirtualReg>>,
    replacements: &mut HashMap<VirtualReg, VirtualReg>,
) {
    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_inst_values = &facts.inst_values[&block.label];
        for (inst_index, inst_value) in block_inst_values.iter().enumerate() {
            let Some(inst_value) = inst_value else {
                continue;
            };
            if inst_value.value != value {
                continue;
            }

            let position = InstPosition(block_index, inst_index);
            if let Some(leader) = leaders[&position] {
                if leader != inst_value.dst {
                    replacements.insert(inst_value.dst, leader);
                }
            }
        }
    }
}

fn is_register_identity_value(values: &ValueInterner, inst_value: InstValue) -> bool {
    matches!(
        values.values.get(inst_value.value),
        Some(ValueKey::Reg(reg)) if *reg == inst_value.dst
    )
}

fn apply_cse_rewrite(
    function: &mut Function,
    replacements: &HashMap<VirtualReg, VirtualReg>,
    merge_phis: &[MergePhi],
) -> bool {
    let mut changed = false;

    for block in &mut function.blocks {
        let old_insts = std::mem::take(&mut block.insts);
        let mut block_phis = merge_phis
            .iter()
            .filter(|phi| phi.block == block.label)
            .collect::<Vec<_>>();
        block_phis.sort_by_key(|phi| phi.dst.index());
        let mut new_insts = Vec::with_capacity(old_insts.len() + block_phis.len());

        for phi in block_phis {
            new_insts.push(Inst::Phi {
                dst: phi.dst,
                incoming: phi.incoming.clone(),
            });
            changed = true;
        }

        for inst in old_insts {
            if inst_dst(&inst).is_some_and(|dst| replacements.contains_key(&dst)) {
                changed = true;
            } else {
                new_insts.push(inst);
            }
        }

        block.insts = new_insts;
    }

    if !replacements.is_empty() {
        for block in &mut function.blocks {
            for inst in &mut block.insts {
                replace_inst_uses(inst, replacements);
            }
            if let Some(terminator) = &mut block.terminator {
                replace_terminator_uses(terminator, replacements);
            }
        }
    }

    changed
}

type CseState = HashMap<VirtualReg, ValueId>;

struct CseAnalysis<'a> {
    pure_functions: &'a HashSet<String>,
    values: ValueInterner,
}

impl DataflowAnalysis for CseAnalysis<'_> {
    type State = CseState;
    type Inst = CseState;

    fn entry_state(&mut self, function: &Function) -> Self::State {
        let mut state = CseState::default();
        for param in &function.params {
            let value = self.values.intern(ValueKey::Reg(*param));
            state.insert(*param, value);
        }
        state
    }

    fn predecessor_state(
        &mut self,
        function: &Function,
        block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        let predecessor_label = &function.blocks[predecessor.0].label;
        let predecessor_output = &blocks[&predecessor].output;
        let mut state = predecessor_output.clone();

        for inst in &function.blocks[block.0].insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };
            let value = incoming
                .get(predecessor_label)
                .map(|value| operand_value(value, predecessor_output, &mut self.values))
                .unwrap_or_else(|| self.values.intern(ValueKey::Reg(*dst)));
            state.insert(*dst, value);
        }

        state
    }

    fn merge_predecessors(
        &mut self,
        _block: &Block,
        predecessors: Vec<Self::State>,
    ) -> Self::State {
        merge_cse_states(predecessors, &mut self.values)
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut available = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            insts.push(available.clone());
            transfer_cse_inst(inst, &mut available, self.pure_functions, &mut self.values);
        }

        (
            BlockState {
                input,
                output: available,
            },
            insts,
        )
    }
}

fn merge_cse_states(mut predecessors: Vec<CseState>, values: &mut ValueInterner) -> CseState {
    match predecessors.len() {
        0 => return CseState::default(),
        1 => return predecessors.pop().unwrap(),
        _ => {}
    }

    let regs = predecessors
        .iter()
        .flat_map(|state| state.keys())
        .copied()
        .collect::<HashSet<_>>();

    regs.into_iter()
        .filter_map(|reg| {
            let first_value = reg_value(&predecessors[0], reg, values);
            predecessors[1..]
                .iter()
                .all(|state| reg_value(state, reg, values) == first_value)
                .then_some((reg, first_value))
        })
        .collect()
}

fn transfer_cse_inst(
    inst: &Inst,
    state: &mut CseState,
    pure_functions: &HashSet<String>,
    values: &mut ValueInterner,
) {
    if let Some(inst_value) = inst_value(inst, state, pure_functions, values) {
        state.insert(inst_value.dst, inst_value.value);
    }
}

#[derive(Clone, Debug)]
struct MergePhi {
    block: String,
    dst: VirtualReg,
    incoming: PhiIncoming,
}

#[derive(Clone, Debug)]
struct PendingMergePhi {
    block: String,
    dst: VirtualReg,
    leaders: Vec<VirtualReg>,
}

fn materialize_merge_phis(
    pending_phis: HashMap<String, PendingMergePhi>,
    predecessor_labels: &HashMap<String, Vec<String>>,
) -> Vec<MergePhi> {
    pending_phis
        .into_iter()
        .filter_map(|(_, pending)| {
            let labels = predecessor_labels.get(&pending.block)?;
            if labels.len() != pending.leaders.len() {
                return None;
            }
            let incoming = labels
                .iter()
                .cloned()
                .zip(pending.leaders.iter().copied().map(Operand::Reg))
                .collect::<PhiIncoming>();
            Some(MergePhi {
                block: pending.block,
                dst: pending.dst,
                incoming,
            })
        })
        .collect()
}

struct ValueAvailabilityAnalysis<'a> {
    value: ValueId,
    value_blocks: &'a HashSet<String>,
    entry_phi_blocks: &'a HashSet<String>,
    inst_values: &'a HashMap<String, Vec<Option<InstValue>>>,
    values: &'a ValueInterner,
    pending_phis: HashMap<String, PendingMergePhi>,
    next_reg: u32,
}

impl DataflowAnalysis for ValueAvailabilityAnalysis<'_> {
    type State = Option<VirtualReg>;
    type Inst = Option<VirtualReg>;

    fn entry_state(&mut self, function: &Function) -> Self::State {
        match self.values.values.get(self.value) {
            Some(ValueKey::Reg(reg)) if function.params.contains(reg) => Some(*reg),
            _ => None,
        }
    }

    fn merge_predecessors(&mut self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        match predecessors.as_slice() {
            [] => None,
            [leader] => *leader,
            [first, rest @ ..] if first.is_some() && rest.iter().all(|leader| leader == first) => {
                *first
            }
            _ if predecessors.iter().all(Option::is_some)
                && self.value_blocks.contains(&block.label)
                && !self.entry_phi_blocks.contains(&block.label)
                && !self.is_register_identity_value() =>
            {
                self.merge_phi_leader(&block.label, &predecessors).or(None)
            }
            _ => None,
        }
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut leader = input;
        let mut insts = Vec::with_capacity(block.insts.len());
        let block_inst_values = &self.inst_values[&block.label];

        for inst_value in block_inst_values {
            insts.push(leader);
            if leader.is_none() {
                if let Some(inst_value) = inst_value {
                    if inst_value.value == self.value {
                        leader = Some(inst_value.dst);
                    }
                }
            }
        }

        (
            BlockState {
                input,
                output: leader,
            },
            insts,
        )
    }
}

impl ValueAvailabilityAnalysis<'_> {
    fn is_register_identity_value(&self) -> bool {
        matches!(self.values.values[self.value], ValueKey::Reg(_))
    }

    fn merge_phi_leader(
        &mut self,
        block: &str,
        leaders: &[Option<VirtualReg>],
    ) -> Option<VirtualReg> {
        if let Some(phi) = self.pending_phis.get(block) {
            return Some(phi.dst);
        }

        let leaders = leaders
            .iter()
            .copied()
            .collect::<Option<Vec<VirtualReg>>>()?;

        let dst = VirtualReg(self.next_reg);
        self.next_reg += 1;
        let block = block.to_owned();
        self.pending_phis.insert(
            block.clone(),
            PendingMergePhi {
                block,
                dst,
                leaders,
            },
        );
        Some(dst)
    }
}

impl ValueKey {
    fn binary(op: BinaryOp, lhs: ValueId, rhs: ValueId) -> Self {
        let (lhs, rhs) = normalize_value_operands(op, lhs, rhs);
        Self::Binary { op, lhs, rhs }
    }

    fn call(
        callee: String,
        args: &[Operand],
        state: &CseState,
        values: &mut ValueInterner,
    ) -> Self {
        Self::Call {
            callee,
            args: args
                .iter()
                .map(|arg| operand_value(arg, state, values))
                .collect(),
        }
    }
}

fn inst_value(
    inst: &Inst,
    state: &CseState,
    pure_functions: &HashSet<String>,
    values: &mut ValueInterner,
) -> Option<InstValue> {
    match inst {
        Inst::Phi { dst, .. } => Some(InstValue {
            dst: *dst,
            value: reg_value(state, *dst, values),
        }),
        Inst::Move { dst, src } => Some(InstValue {
            dst: *dst,
            value: reg_value(state, *src, values),
        }),
        Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        } => Some(InstValue {
            dst: *dst,
            value: values.intern(ValueKey::Imm(*value)),
        }),
        Inst::Load {
            dst,
            src: LoadSource::Label(label),
        } => Some(InstValue {
            dst: *dst,
            value: values.intern(ValueKey::Label(label.clone())),
        }),
        Inst::Load { dst, .. } => Some(InstValue {
            dst: *dst,
            value: values.intern(ValueKey::Reg(*dst)),
        }),
        Inst::Call {
            dst: Some(dst),
            callee,
            args,
        } if pure_functions.contains(callee) => {
            let value = ValueKey::call(callee.clone(), args, state, values);
            Some(InstValue {
                dst: *dst,
                value: values.intern(value),
            })
        }
        Inst::Call { dst: Some(dst), .. } => Some(InstValue {
            dst: *dst,
            value: values.intern(ValueKey::Reg(*dst)),
        }),
        Inst::AddrOf { dst, src } => Some(InstValue {
            dst: *dst,
            value: values.intern(ValueKey::AddrOf(src.clone())),
        }),
        Inst::Binary { op, dst, lhs, rhs } => {
            let value = ValueKey::binary(
                *op,
                operand_value(lhs, state, values),
                operand_value(rhs, state, values),
            );
            Some(InstValue {
                dst: *dst,
                value: values.intern(value),
            })
        }
        Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { dst: None, .. } => None,
    }
}

fn inst_dst(inst: &Inst) -> Option<VirtualReg> {
    match inst {
        Inst::Phi { dst, .. }
        | Inst::Move { dst, .. }
        | Inst::Load { dst, .. }
        | Inst::AddrOf { dst, .. }
        | Inst::Binary { dst, .. } => Some(*dst),
        Inst::Call { dst, .. } => *dst,
        Inst::Store { .. } | Inst::Zero { .. } => None,
    }
}

fn reg_value(state: &CseState, reg: VirtualReg, values: &mut ValueInterner) -> ValueId {
    state
        .get(&reg)
        .copied()
        .unwrap_or_else(|| values.intern(ValueKey::Reg(reg)))
}

fn operand_value(operand: &Operand, state: &CseState, values: &mut ValueInterner) -> ValueId {
    match operand {
        Operand::Imm(value) => values.intern(ValueKey::Imm(*value)),
        Operand::Reg(reg) => reg_value(state, *reg, values),
    }
}

fn normalize_value_operands(
    op: BinaryOp,
    mut lhs: ValueId,
    mut rhs: ValueId,
) -> (ValueId, ValueId) {
    if is_commutative(op) && rhs < lhs {
        std::mem::swap(&mut lhs, &mut rhs);
    }
    (lhs, rhs)
}

fn is_commutative(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::Add
            | BinaryOp::Mul
            | BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Xor
            | BinaryOp::Eq
            | BinaryOp::NotEq
    )
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for value in incoming.values_mut() {
                replace_operand(value, replacements);
            }
        }
        Inst::Move { src, .. } => {
            if let Some(replacement) = replacements.get(src) {
                *src = *replacement;
            }
        }
        Inst::Load {
            src: LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } => {}
        Inst::AddrOf { .. } => {}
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

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Address::Mem(mem) = address {
        if let Some(replacement) = replacements.get(&mem.base) {
            mem.base = *replacement;
        }
    }
}

fn replace_terminator_uses(
    terminator: &mut Terminator,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) {
    match terminator {
        Terminator::Branch { cond, .. } => replace_branch_cond(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_branch_cond(cond: &mut BranchCond, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match cond {
        BranchCond::Truthy(cond) => replace_operand(cond, replacements),
        BranchCond::Compare { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
        }
    }
}

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, VirtualReg>) {
    let Operand::Reg(reg) = operand else {
        return;
    };
    if let Some(replacement) = replacements.get(reg) {
        *operand = Operand::Reg(*replacement);
    }
}
