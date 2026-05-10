use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::error::IrError;
use crate::ir::{BinaryOp, Block, Function, Inst, LoadSource, Operand, VirtualReg};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstPosition(pub usize, pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockPosition(pub usize);

#[derive(Clone, Debug, Default)]
pub struct InstDataflow {
    pub live_before: HashSet<VirtualReg>,
    pub live_after: HashSet<VirtualReg>,
    pub const_before: ConstState,
    pub const_after: ConstState,
    pub required: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockDataflow {
    pub input: DataflowState,
    pub output: DataflowState,
}

#[derive(Clone, Debug, Default)]
pub struct Dataflow {
    pub blocks: HashMap<BlockPosition, BlockDataflow>,
    pub insts: HashMap<InstPosition, InstDataflow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstValue {
    Unknown,
    Const(i32),
    NonConst,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConstState {
    pub values: HashMap<VirtualReg, ConstValue>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataflowState {
    pub live: HashSet<VirtualReg>,
    pub required: HashSet<VirtualReg>,
    pub constants: ConstState,
}

#[derive(Clone, Debug)]
struct Cfg {
    predecessors: HashMap<BlockPosition, Vec<BlockPosition>>,
    successors: HashMap<BlockPosition, Vec<BlockPosition>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AnalysisBlock<State> {
    pub(crate) input: State,
    pub(crate) output: State,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AnalysisDataflow<State, Inst> {
    pub(crate) blocks: HashMap<BlockPosition, AnalysisBlock<State>>,
    pub(crate) insts: HashMap<InstPosition, Inst>,
}

pub(crate) trait DataflowAnalysis {
    type State: Clone + Default + PartialEq + Eq;
    type Inst: Clone + Default;

    fn entry_state(&self, _function: &Function) -> Self::State {
        Self::State::default()
    }

    fn predecessor_state(
        &self,
        _function: &Function,
        _block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        blocks[&predecessor].output.clone()
    }

    fn successor_state(
        &self,
        _function: &Function,
        _block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        blocks[&successor].input.clone()
    }

    fn merge_predecessors(&self, _block: &Block, _predecessors: Vec<Self::State>) -> Self::State {
        Self::State::default()
    }

    fn merge_successors(&self, _block: &Block, _successors: Vec<Self::State>) -> Self::State {
        Self::State::default()
    }

    fn analyze_block(
        &self,
        block: &Block,
        input: Self::State,
        output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>);
}

#[derive(Clone, Debug, Default)]
struct ConstInstDataflow {
    const_before: ConstState,
    const_after: ConstState,
}

#[derive(Clone, Debug, Default)]
struct LivenessInstDataflow {
    live_before: HashSet<VirtualReg>,
    live_after: HashSet<VirtualReg>,
}

#[derive(Clone, Debug, Default)]
struct RequiredInstDataflow {
    required: bool,
}

struct ConstAnalysis;
struct LivenessAnalysis;
struct RequiredAnalysis;
struct CombinedAnalysis;

pub fn analyze_dataflow(function: &Function) -> Result<Dataflow, IrError> {
    let dataflow = run_dataflow(function, CombinedAnalysis)?;
    let blocks = dataflow
        .blocks
        .into_iter()
        .map(|(position, block)| {
            (
                position,
                BlockDataflow {
                    input: block.input,
                    output: block.output,
                },
            )
        })
        .collect();

    Ok(Dataflow {
        blocks,
        insts: dataflow.insts,
    })
}

pub(crate) fn run_dataflow<A: DataflowAnalysis>(
    function: &Function,
    analysis: A,
) -> Result<AnalysisDataflow<A::State, A::Inst>, IrError> {
    let labels = function.block_labels();
    let cfg = build_cfg(function, &labels)?;
    let mut blocks = block_positions(function)
        .map(|position| (position, AnalysisBlock::default()))
        .collect::<HashMap<_, _>>();
    let mut insts = HashMap::new();
    let mut queued = block_positions(function).collect::<HashSet<_>>();
    let mut pending = queued.iter().copied().collect::<VecDeque<_>>();

    while let Some(position) = pending.pop_front() {
        queued.remove(&position);
        let predecessors = cfg.predecessors[&position]
            .iter()
            .map(|predecessor| {
                analysis.predecessor_state(function, position, *predecessor, &blocks)
            })
            .chain((position.0 == 0).then(|| analysis.entry_state(function)))
            .collect::<Vec<_>>();
        let successors = cfg.successors[&position]
            .iter()
            .map(|successor| analysis.successor_state(function, position, *successor, &blocks))
            .collect::<Vec<_>>();
        let block = &function.blocks[position.0];
        let input = analysis.merge_predecessors(block, predecessors);
        let output = analysis.merge_successors(block, successors);
        let (new_block_dataflow, new_inst_dataflow) = analysis.analyze_block(block, input, output);
        for (inst_index, inst_dataflow) in new_inst_dataflow.into_iter().enumerate() {
            insts.insert(InstPosition(position.0, inst_index), inst_dataflow);
        }

        let block_dataflow = blocks
            .get_mut(&position)
            .expect("dataflow block entry should exist");
        if *block_dataflow == new_block_dataflow {
            continue;
        }
        *block_dataflow = new_block_dataflow;

        for predecessor in &cfg.predecessors[&position] {
            if queued.insert(*predecessor) {
                pending.push_back(*predecessor);
            }
        }
        for successor in &cfg.successors[&position] {
            if queued.insert(*successor) {
                pending.push_back(*successor);
            }
        }
    }

    Ok(AnalysisDataflow { blocks, insts })
}

pub fn analyze_block_dataflow(
    block: &Block,
    predecessors: Vec<DataflowState>,
    successors: Vec<DataflowState>,
) -> (BlockDataflow, Vec<InstDataflow>) {
    let analysis = CombinedAnalysis;
    let input = analysis.merge_predecessors(block, predecessors);
    let output = analysis.merge_successors(block, successors);
    let (block_dataflow, insts) = analysis.analyze_block(block, input, output);

    (
        BlockDataflow {
            input: block_dataflow.input,
            output: block_dataflow.output,
        },
        insts,
    )
}

impl DataflowAnalysis for ConstAnalysis {
    type State = ConstState;
    type Inst = ConstInstDataflow;

    fn entry_state(&self, function: &Function) -> Self::State {
        entry_const_state(function)
    }

    fn predecessor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        phi_edge_constants(
            &function.blocks[block.0].insts,
            &function.blocks[predecessor.0].label,
            &blocks[&predecessor].output,
        )
    }

    fn merge_predecessors(&self, _block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| merge_const_states(&lhs, &rhs))
            .unwrap_or_default()
    }

    fn analyze_block(
        &self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>) {
        let mut constants = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            let const_before = constants.clone();
            transfer_const_inst(inst, &mut constants);
            insts.push(ConstInstDataflow {
                const_before,
                const_after: constants.clone(),
            });
        }

        (
            AnalysisBlock {
                input,
                output: constants,
            },
            insts,
        )
    }
}

impl DataflowAnalysis for LivenessAnalysis {
    type State = HashSet<VirtualReg>;
    type Inst = LivenessInstDataflow;

    fn successor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        let mut state = blocks[&successor].input.clone();
        state.extend(phi_edge_uses(
            &function.blocks[successor.0].insts,
            &function.blocks[block.0].label,
        ));
        state
    }

    fn merge_successors(&self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        merge_reg_sets(successors)
    }

    fn analyze_block(
        &self,
        block: &Block,
        _input: Self::State,
        output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>) {
        let mut state = output.clone();
        if let Some(terminator) = &block.terminator {
            state.extend(terminator.uses());
        }

        let mut insts = vec![LivenessInstDataflow::default(); block.insts.len()];
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let live_after = state.clone();
            for reg in inst.defs() {
                state.remove(&reg);
            }
            if !matches!(inst, Inst::Phi { .. }) {
                state.extend(inst.uses());
            }
            insts[inst_index] = LivenessInstDataflow {
                live_before: state.clone(),
                live_after,
            };
        }

        (
            AnalysisBlock {
                input: state,
                output,
            },
            insts,
        )
    }
}

impl DataflowAnalysis for RequiredAnalysis {
    type State = HashSet<VirtualReg>;
    type Inst = RequiredInstDataflow;

    fn merge_successors(&self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        merge_reg_sets(successors)
    }

    fn analyze_block(
        &self,
        block: &Block,
        _input: Self::State,
        output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>) {
        let mut state = output.clone();
        if let Some(terminator) = &block.terminator {
            state.extend(terminator.uses());
        }

        let mut insts = vec![RequiredInstDataflow::default(); block.insts.len()];
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let defs = inst.defs();
            let uses = inst.uses();
            let required = matches!(
                inst,
                Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. }
            ) || defs.iter().any(|reg| state.contains(reg));

            for reg in defs {
                state.remove(&reg);
            }
            if required {
                state.extend(uses);
            }

            insts[inst_index] = RequiredInstDataflow { required };
        }

        (
            AnalysisBlock {
                input: state,
                output,
            },
            insts,
        )
    }
}

impl DataflowAnalysis for CombinedAnalysis {
    type State = DataflowState;
    type Inst = InstDataflow;

    fn entry_state(&self, function: &Function) -> Self::State {
        DataflowState {
            constants: ConstAnalysis.entry_state(function),
            ..DataflowState::default()
        }
    }

    fn predecessor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        DataflowState {
            constants: phi_edge_constants(
                &function.blocks[block.0].insts,
                &function.blocks[predecessor.0].label,
                &blocks[&predecessor].output.constants,
            ),
            ..DataflowState::default()
        }
    }

    fn successor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        let mut live = blocks[&successor].input.live.clone();
        live.extend(phi_edge_uses(
            &function.blocks[successor.0].insts,
            &function.blocks[block.0].label,
        ));
        DataflowState {
            live,
            required: blocks[&successor].input.required.clone(),
            ..DataflowState::default()
        }
    }

    fn merge_predecessors(&self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        DataflowState {
            constants: ConstAnalysis.merge_predecessors(
                block,
                predecessors
                    .into_iter()
                    .map(|predecessor| predecessor.constants)
                    .collect(),
            ),
            ..DataflowState::default()
        }
    }

    fn merge_successors(&self, block: &Block, successors: Vec<Self::State>) -> Self::State {
        let (live_successors, required_successors): (Vec<_>, Vec<_>) = successors
            .into_iter()
            .map(|successor| (successor.live, successor.required))
            .unzip();
        DataflowState {
            live: LivenessAnalysis.merge_successors(block, live_successors),
            required: RequiredAnalysis.merge_successors(block, required_successors),
            ..DataflowState::default()
        }
    }

    fn analyze_block(
        &self,
        block: &Block,
        input: Self::State,
        output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>) {
        let (const_block, const_insts) =
            ConstAnalysis.analyze_block(block, input.constants, output.constants);
        let (live_block, live_insts) =
            LivenessAnalysis.analyze_block(block, input.live, output.live);
        let (required_block, required_insts) =
            RequiredAnalysis.analyze_block(block, input.required, output.required);

        let insts = const_insts
            .into_iter()
            .zip(live_insts)
            .zip(required_insts)
            .map(|((const_inst, live_inst), required_inst)| InstDataflow {
                live_before: live_inst.live_before,
                live_after: live_inst.live_after,
                const_before: const_inst.const_before,
                const_after: const_inst.const_after,
                required: required_inst.required,
            })
            .collect();

        (
            AnalysisBlock {
                input: DataflowState {
                    live: live_block.input,
                    required: required_block.input,
                    constants: const_block.input,
                },
                output: DataflowState {
                    live: live_block.output,
                    required: required_block.output,
                    constants: const_block.output,
                },
            },
            insts,
        )
    }
}

fn build_cfg(function: &Function, labels: &HashMap<&str, usize>) -> Result<Cfg, IrError> {
    let mut predecessors = HashMap::new();
    let mut successors = HashMap::new();
    for position in block_positions(function) {
        predecessors.insert(position, Vec::new());
        successors.insert(position, Vec::new());
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let position = BlockPosition(block_index);
        for successor in block.successor_labels() {
            let Some(successor_index) = labels.get(successor).copied() else {
                return Err(IrError::lowering(
                    format!("unknown successor block `{successor}`"),
                    None,
                ));
            };
            let successor = BlockPosition(successor_index);
            successors
                .get_mut(&position)
                .expect("successor list should exist")
                .push(successor);
            predecessors
                .get_mut(&successor)
                .expect("predecessor list should exist")
                .push(position);
        }
    }

    Ok(Cfg {
        predecessors,
        successors,
    })
}

fn block_positions(function: &Function) -> impl Iterator<Item = BlockPosition> {
    (0..function.blocks.len()).map(BlockPosition)
}

fn merge_reg_sets(states: Vec<HashSet<VirtualReg>>) -> HashSet<VirtualReg> {
    states
        .into_iter()
        .fold(HashSet::new(), |mut merged, state| {
            merged.extend(state);
            merged
        })
}

fn entry_const_state(function: &Function) -> ConstState {
    let mut constants = ConstState::default();
    for param in &function.params {
        constants.values.insert(*param, ConstValue::NonConst);
    }
    constants
}

fn merge_const_states(lhs: &ConstState, rhs: &ConstState) -> ConstState {
    let regs = lhs
        .values
        .keys()
        .chain(rhs.values.keys())
        .copied()
        .collect::<HashSet<_>>();
    let values = regs
        .into_iter()
        .filter_map(|reg| {
            let value = merge_const_values(lhs.value(reg), rhs.value(reg));
            (value != ConstValue::Unknown).then_some((reg, value))
        })
        .collect::<HashMap<_, _>>();
    ConstState { values }
}

fn merge_const_values(lhs: ConstValue, rhs: ConstValue) -> ConstValue {
    match (lhs, rhs) {
        (ConstValue::Unknown, value) | (value, ConstValue::Unknown) => value,
        (ConstValue::Const(lhs), ConstValue::Const(rhs)) if lhs == rhs => ConstValue::Const(lhs),
        _ => ConstValue::NonConst,
    }
}

fn phi_edge_constants(
    successor_insts: &[Inst],
    predecessor_label: &str,
    predecessor_output: &ConstState,
) -> ConstState {
    let mut state = predecessor_output.clone();

    for inst in successor_insts {
        let Inst::Phi { dst, incoming } = inst else {
            continue;
        };
        let value = incoming
            .iter()
            .find(|incoming| incoming.pred == predecessor_label)
            .map(|incoming| const_operand_value(&incoming.value, predecessor_output))
            .unwrap_or(ConstValue::Unknown);
        state.set(*dst, value);
    }

    state
}

fn transfer_const_inst(inst: &Inst, state: &mut ConstState) {
    match inst {
        Inst::Phi { .. } => {}
        Inst::Load { dst, src } => {
            let value = match src {
                LoadSource::Imm(value) => ConstValue::Const(*value),
                LoadSource::Address(_) | LoadSource::Label(_) => ConstValue::NonConst,
            };
            state.set(*dst, value);
        }
        Inst::AddrOf { dst, .. } => state.set(*dst, ConstValue::NonConst),
        Inst::Store { .. } | Inst::Zero { .. } => {}
        Inst::Binary { op, dst, lhs, rhs } => {
            let lhs = const_operand_value(lhs, state);
            let rhs = const_operand_value(rhs, state);
            let value = match (lhs, rhs) {
                (ConstValue::Const(lhs), ConstValue::Const(rhs)) => {
                    fold_binary(*op, lhs, rhs).map_or(ConstValue::NonConst, ConstValue::Const)
                }
                (ConstValue::NonConst, _) | (_, ConstValue::NonConst) => ConstValue::NonConst,
                _ => ConstValue::Unknown,
            };
            state.set(*dst, value);
        }
        Inst::Call { dst, .. } => {
            if let Some(dst) = dst {
                state.set(*dst, ConstValue::NonConst);
            }
        }
    }
}

impl ConstState {
    pub fn value(&self, reg: VirtualReg) -> ConstValue {
        self.values
            .get(&reg)
            .copied()
            .unwrap_or(ConstValue::Unknown)
    }

    fn set(&mut self, reg: VirtualReg, value: ConstValue) {
        if value == ConstValue::Unknown {
            self.values.remove(&reg);
        } else {
            self.values.insert(reg, value);
        }
    }
}

pub fn const_operand_value(operand: &Operand, state: &ConstState) -> ConstValue {
    match operand {
        Operand::Imm(value) => ConstValue::Const(*value),
        Operand::Reg(reg) => state.value(*reg),
    }
}

pub fn fold_binary(op: BinaryOp, lhs: i32, rhs: i32) -> Option<i32> {
    let shift = (rhs as u32) & 31;
    match op {
        BinaryOp::Add => lhs.checked_add(rhs),
        BinaryOp::Sub => lhs.checked_sub(rhs),
        BinaryOp::Mul => lhs.checked_mul(rhs),
        BinaryOp::Div => lhs.checked_div(rhs),
        BinaryOp::Mod => lhs.checked_rem(rhs),
        BinaryOp::And => Some(lhs & rhs),
        BinaryOp::Or => Some(lhs | rhs),
        BinaryOp::Xor => Some(lhs ^ rhs),
        BinaryOp::Shl => Some(lhs.wrapping_shl(shift)),
        BinaryOp::Shr => Some(((lhs as u32) >> shift) as i32),
        BinaryOp::Sar => Some(lhs >> shift),
        BinaryOp::Lt => Some((lhs < rhs) as i32),
        BinaryOp::Gt => Some((lhs > rhs) as i32),
        BinaryOp::Le => Some((lhs <= rhs) as i32),
        BinaryOp::Ge => Some((lhs >= rhs) as i32),
        BinaryOp::Eq => Some((lhs == rhs) as i32),
        BinaryOp::NotEq => Some((lhs != rhs) as i32),
    }
}

fn phi_edge_uses(successor_insts: &[Inst], predecessor_label: &str) -> Vec<VirtualReg> {
    let mut uses = Vec::new();

    for inst in successor_insts {
        let Inst::Phi { incoming, .. } = inst else {
            continue;
        };
        uses.extend(incoming.iter().filter_map(|incoming| {
            if incoming.pred == predecessor_label {
                match &incoming.value {
                    Operand::Reg(reg) => Some(*reg),
                    Operand::Imm(_) => None,
                }
            } else {
                None
            }
        }));
    }

    uses
}
