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

pub fn analyze_dataflow(function: &Function) -> Result<Dataflow, IrError> {
    let labels = function.block_labels();
    let cfg = build_cfg(function, &labels)?;
    let mut blocks = block_positions(function)
        .map(|position| (position, BlockDataflow::default()))
        .collect::<HashMap<_, _>>();
    let mut insts = HashMap::new();
    let mut queued = block_positions(function).collect::<HashSet<_>>();
    let mut pending = queued.iter().copied().collect::<VecDeque<_>>();

    while let Some(position) = pending.pop_front() {
        queued.remove(&position);
        let predecessors = cfg.predecessors[&position]
            .iter()
            .map(|predecessor| {
                let mut state = blocks[predecessor].output.clone();
                state.constants = phi_edge_constants(
                    &function.blocks[position.0].insts,
                    &function.blocks[predecessor.0].label,
                    &state.constants,
                );
                state
            })
            .chain((position.0 == 0).then(|| entry_dataflow_state(function)))
            .collect::<Vec<_>>();
        let successors = cfg.successors[&position]
            .iter()
            .map(|successor| {
                let mut state = blocks[successor].input.clone();
                state.live.extend(phi_edge_uses(
                    &function.blocks[successor.0].insts,
                    &function.blocks[position.0].label,
                ));
                state
            })
            .collect::<Vec<_>>();
        let (new_block_dataflow, new_inst_dataflow) =
            analyze_block_dataflow(&function.blocks[position.0], predecessors, successors);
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

    Ok(Dataflow { blocks, insts })
}

pub fn analyze_block_dataflow(
    block: &Block,
    predecessors: Vec<DataflowState>,
    successors: Vec<DataflowState>,
) -> (BlockDataflow, Vec<InstDataflow>) {
    let mut output = DataflowState::default();
    for successor in successors {
        output.live.extend(successor.live);
        output.required.extend(successor.required);
    }

    let mut constants = predecessors
        .into_iter()
        .map(|predecessor| predecessor.constants)
        .reduce(|lhs, rhs| merge_const_states(&lhs, &rhs))
        .unwrap_or_default();

    let input_constants = constants.clone();
    let mut insts = vec![InstDataflow::default(); block.insts.len()];
    for (inst_index, inst) in block.insts.iter().enumerate() {
        insts[inst_index].const_before = constants.clone();
        transfer_const_inst(inst, &mut constants);
        insts[inst_index].const_after = constants.clone();
    }
    output.constants = constants;

    let mut state = output.clone();
    if let Some(terminator) = &block.terminator {
        for reg in terminator.uses() {
            state.live.insert(reg);
            state.required.insert(reg);
        }
    }

    for (inst_index, inst) in block.insts.iter().enumerate().rev() {
        let live_after = state.live.clone();
        let defs = inst.defs();
        let uses = inst.uses();
        let required = matches!(
            inst,
            Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. }
        ) || defs.iter().any(|reg| state.required.contains(reg));

        for reg in defs {
            state.live.remove(&reg);
            state.required.remove(&reg);
        }
        if !matches!(inst, Inst::Phi { .. }) {
            state.live.extend(uses.iter().copied());
        }
        if required {
            state.required.extend(uses);
        }

        insts[inst_index] = InstDataflow {
            live_before: state.live.clone(),
            live_after,
            const_before: insts[inst_index].const_before.clone(),
            const_after: insts[inst_index].const_after.clone(),
            required,
        };
    }
    state.constants = input_constants;

    (
        BlockDataflow {
            input: state,
            output,
        },
        insts,
    )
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

fn entry_dataflow_state(function: &Function) -> DataflowState {
    let mut constants = ConstState::default();
    for param in &function.params {
        constants.values.insert(*param, ConstValue::NonConst);
    }
    DataflowState {
        constants,
        ..DataflowState::default()
    }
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
