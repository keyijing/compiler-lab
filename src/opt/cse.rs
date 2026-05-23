use std::collections::{HashMap, HashSet};

use crate::ir::{
    BinaryOp, Block, BlockPosition, BlockState, DataflowAnalysis, Function, Inst, InstPosition,
    LoadSource, Object, Operand, PhiIncoming, Program, VirtualReg, analyze_dataflow, build_cfg,
};

pub(super) fn eliminate_common_expressions(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;
    for function in &mut program.functions {
        let facts = analyze_function_values(function, &pure_functions);
        let (inst_leaders, merge_phis) = find_value_replacements(function, &facts);
        changed |= apply_cse_rewrite(function, &inst_leaders, &merge_phis);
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
    block_positions: HashMap<String, usize>,
    insts: HashMap<InstPosition, Option<InstValue>>,
    values: ValueInterner,
    next_reg: u32,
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
    let block_positions = function
        .blocks
        .iter()
        .enumerate()
        .map(|(position, block)| (block.label.clone(), position))
        .collect::<HashMap<_, _>>();
    let values = analysis.values;

    FunctionValueFacts {
        predecessor_labels,
        block_positions,
        insts: dataflow.insts,
        values,
        next_reg,
    }
}

fn find_value_replacements(
    function: &Function,
    facts: &FunctionValueFacts,
) -> (HashMap<InstPosition, VirtualReg>, Vec<MergePhi>) {
    let mut inst_leaders = HashMap::new();
    let mut merge_phis = Vec::new();
    let mut next_reg = facts.next_reg;

    for (value, _) in facts
        .values
        .values
        .iter()
        .enumerate()
        .filter(|(_, value)| !matches!(value, ValueKey::Imm(_) | ValueKey::Reg(_)))
    {
        let mut availability = ValueAvailabilityAnalysis {
            value,
            insts: &facts.insts,
            block_positions: &facts.block_positions,
            pending_phis: HashMap::new(),
            next_reg,
        };
        let value_dataflow = analyze_dataflow(function, &mut availability)
            .expect("value availability analysis requires a valid CFG");
        let pending_phis = availability.pending_phis;
        next_reg = availability.next_reg;
        let value_merge_phis = materialize_merge_phis(
            function,
            pending_phis,
            &facts.predecessor_labels,
            &value_dataflow.blocks,
        );
        merge_phis.extend(value_merge_phis);

        for (block_index, block) in function.blocks.iter().enumerate() {
            for inst_index in 0..block.insts.len() {
                let position = InstPosition(block_index, inst_index);
                let Some(inst_value) = facts.insts[&position] else {
                    continue;
                };
                if inst_value.value != value {
                    continue;
                }

                if let Some(leader) = &value_dataflow.insts[&position] {
                    inst_leaders.insert(position, *leader);
                }
            }
        }
    }

    (inst_leaders, merge_phis)
}

fn apply_cse_rewrite(
    function: &mut Function,
    inst_leaders: &HashMap<InstPosition, VirtualReg>,
    merge_phis: &[MergePhi],
) -> bool {
    let mut changed = false;

    for (block_index, block) in function.blocks.iter_mut().enumerate() {
        let block_label = block.label.clone();
        let old_insts = std::mem::take(&mut block.insts);
        let mut block_phis = merge_phis
            .iter()
            .filter(|phi| phi.block == block_label)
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

        for (inst_index, inst) in old_insts.into_iter().enumerate() {
            let position = InstPosition(block_index, inst_index);
            if let Some(leader) = inst_leaders.get(&position).copied()
                && let Some(dst) = inst_dst(&inst)
            {
                new_insts.push(Inst::Move { dst, src: leader });
                changed = true;
            } else {
                new_insts.push(inst);
            }
        }

        block.insts = new_insts;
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
    type Inst = Option<InstValue>;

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
            let inst_value = inst_value(inst, &available, self.pure_functions, &mut self.values);
            insts.push(inst_value);
            if let Some(inst_value) = inst_value {
                available.insert(inst_value.dst, inst_value.value);
            }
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

#[derive(Clone, Debug)]
struct MergePhi {
    block: String,
    dst: VirtualReg,
    incoming: PhiIncoming,
}

fn materialize_merge_phis(
    function: &Function,
    pending_phis: HashMap<String, VirtualReg>,
    predecessor_labels: &HashMap<String, Vec<String>>,
    blocks: &HashMap<BlockPosition, BlockState<ValueAvailabilityState>>,
) -> Vec<MergePhi> {
    let block_positions = function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label.as_str(), BlockPosition(index)))
        .collect::<HashMap<_, _>>();
    let mut merge_phis = Vec::new();

    for (block, dst) in pending_phis {
        let Some(block_position) = block_positions.get(block.as_str()).copied() else {
            continue;
        };
        if blocks
            .get(&block_position)
            .and_then(|block| block.input.leader)
            != Some(dst)
        {
            continue;
        }

        let Some(labels) = predecessor_labels.get(&block) else {
            continue;
        };
        let Some(leaders) = labels
            .iter()
            .map(|label| {
                let predecessor = block_positions.get(label.as_str())?;
                blocks.get(predecessor)?.output.leader
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };

        let incoming = labels
            .iter()
            .cloned()
            .zip(leaders.into_iter().map(Operand::Reg))
            .collect::<PhiIncoming>();
        merge_phis.push(MergePhi {
            block,
            dst,
            incoming,
        });
    }

    merge_phis
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ValueAvailabilityState {
    defined: bool,
    needed: bool,
    leader: Option<VirtualReg>,
}

struct ValueAvailabilityAnalysis<'a> {
    value: ValueId,
    insts: &'a HashMap<InstPosition, Option<InstValue>>,
    block_positions: &'a HashMap<String, usize>,
    pending_phis: HashMap<String, VirtualReg>,
    next_reg: u32,
}

impl DataflowAnalysis for ValueAvailabilityAnalysis<'_> {
    type State = ValueAvailabilityState;
    type Inst = Option<VirtualReg>;

    fn entry_state(&mut self, _function: &Function) -> Self::State {
        ValueAvailabilityState::default()
    }

    fn merge_predecessors(&mut self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        if predecessors.is_empty() || !predecessors.iter().all(|state| state.defined) {
            return ValueAvailabilityState::default();
        }

        ValueAvailabilityState {
            defined: true,
            leader: self.pending_phis.get(&block.label).copied(),
            ..ValueAvailabilityState::default()
        }
    }

    fn merge_successors(&mut self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        ValueAvailabilityState {
            needed: successors.iter().any(|state| state.needed),
            ..ValueAvailabilityState::default()
        }
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        mut input: Self::State,
        mut output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let block_position = self.block_positions[&block.label];
        let mut leader = input.leader.clone();
        let mut defined = input.defined;
        let mut needed = output.needed;
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst_index in 0..block.insts.len() {
            let position = InstPosition(block_position, inst_index);
            if let Some(inst_value) = self.insts[&position] {
                if inst_value.value == self.value {
                    insts.push(leader);
                    if leader.is_none() {
                        leader = Some(inst_value.dst);
                    }
                    defined = true;
                    needed = true;
                    continue;
                }
            }
            insts.push(None);
        }

        input.needed = needed && input.defined;
        if input.needed && input.leader.is_none() {
            self.create_pending_phi(block);
        }

        output.defined = defined;
        output.leader = leader;

        (BlockState { input, output }, insts)
    }
}

impl ValueAvailabilityAnalysis<'_> {
    fn block_has_value_phi(&self, block: &Block) -> bool {
        block.insts.iter().enumerate().any(|(inst_index, inst)| {
            let position = InstPosition(self.block_positions[&block.label], inst_index);
            let inst_value = self.insts[&position];
            matches!(inst, Inst::Phi { .. })
                && inst_value.is_some_and(|inst_value| inst_value.value == self.value)
        })
    }

    fn create_pending_phi(&mut self, block: &Block) {
        if self.block_has_value_phi(block) || self.pending_phis.contains_key(&block.label) {
            return;
        }

        let dst = VirtualReg(self.next_reg);
        self.next_reg += 1;
        self.pending_phis.insert(block.label.clone(), dst);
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
