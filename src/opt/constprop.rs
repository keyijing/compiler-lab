use std::collections::HashMap;

use crate::ir::{
    Address, BinaryOp, Block, BlockPosition, BlockState, BranchCond, CompareOp, DataflowAnalysis,
    Function, FunctionState, Inst, InstPosition, LoadSource, Object, Operand, Program, Terminator,
    VirtualReg, analyze_dataflow,
};

pub(super) fn propagate_constants(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let mut analysis = ConstAnalysis;
        let dataflow = analyze_dataflow(function, &mut analysis)
            .expect("constant propagation requires a valid CFG");
        changed |= propagate_function_constants(function, &dataflow);
    }
    changed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConstValue {
    Unknown,
    Const(i32),
    NonConst,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ConstKey {
    Reg(VirtualReg),
    Object(Object),
}

type ConstState = HashMap<ConstKey, ConstValue>;

struct ConstAnalysis;

type ConstDataflow = FunctionState<ConstState, ConstState>;

impl DataflowAnalysis for ConstAnalysis {
    type State = ConstState;
    type Inst = ConstState;

    fn entry_state(&mut self, function: &Function) -> Self::State {
        let mut constants = ConstState::default();
        for param in &function.params {
            constants.insert(ConstKey::Reg(*param), ConstValue::NonConst);
        }
        for object in &function.objects {
            constants.insert(ConstKey::Object(object.clone()), ConstValue::NonConst);
        }
        constants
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
                .map(|value| const_operand_value(value, predecessor_output))
                .unwrap_or(ConstValue::Unknown);
            set_const_value(&mut state, ConstKey::Reg(*dst), value);
        }

        state
    }

    fn merge_predecessors(
        &mut self,
        _block: &Block,
        predecessors: Vec<Self::State>,
    ) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| merge_const_states(&lhs, &rhs))
            .unwrap_or_default()
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut constants = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            let const_before = constants.clone();
            transfer_const_inst(inst, &mut constants);
            insts.push(const_before);
        }

        (
            BlockState {
                input,
                output: constants,
            },
            insts,
        )
    }
}

fn propagate_function_constants(function: &mut Function, dataflow: &ConstDataflow) -> bool {
    let mut changed = false;
    let labels = function
        .block_labels()
        .into_iter()
        .map(|(label, index)| (label.to_string(), index))
        .collect::<HashMap<_, _>>();

    for (block_index, block) in function.blocks.iter_mut().enumerate() {
        for (inst_index, inst) in block.insts.iter_mut().enumerate() {
            let position = InstPosition(block_index, inst_index);
            let Some(state_before) = dataflow.insts.get(&position) else {
                continue;
            };
            changed |= replace_inst_operands(inst, state_before, &labels, dataflow);
            let mut state_after = state_before.clone();
            transfer_const_inst(inst, &mut state_after);
            changed |= fold_inst(inst, &state_after);
        }

        if let Some(terminator) = &mut block.terminator {
            let state = dataflow
                .blocks
                .get(&BlockPosition(block_index))
                .map(|block_dataflow| block_dataflow.output.clone())
                .unwrap_or_default();
            changed |= replace_terminator_operands(terminator, &state);
            changed |= simplify_terminator(terminator);
        }
    }

    changed
}

fn replace_inst_operands(
    inst: &mut Inst,
    state: &ConstState,
    labels: &HashMap<String, usize>,
    dataflow: &ConstDataflow,
) -> bool {
    match inst {
        Inst::Phi { incoming, .. } => {
            let mut changed = false;
            for (pred, value) in incoming {
                let Some(predecessor_index) = labels.get(pred).copied() else {
                    continue;
                };
                let Some(predecessor) = dataflow.blocks.get(&BlockPosition(predecessor_index))
                else {
                    continue;
                };
                changed |= replace_operand(value, &predecessor.output);
            }
            changed
        }
        Inst::Move { .. } => false,
        Inst::Load { .. } | Inst::AddrOf { .. } | Inst::Zero { .. } => false,
        Inst::Store { src, .. } => replace_operand(src, state),
        Inst::Binary { lhs, rhs, .. } => {
            let mut changed = false;
            changed |= replace_operand(lhs, state);
            changed |= replace_operand(rhs, state);
            changed
        }
        Inst::Call { args, .. } => args
            .iter_mut()
            .map(|arg| replace_operand(arg, state))
            .any(|changed| changed),
    }
}

fn replace_terminator_operands(terminator: &mut Terminator, state: &ConstState) -> bool {
    match terminator {
        Terminator::Branch { cond, .. } => replace_branch_cond_operands(cond, state),
        Terminator::Jump { .. } => false,
        Terminator::Ret { value } => value
            .as_mut()
            .map(|value| replace_operand(value, state))
            .unwrap_or(false),
    }
}

fn replace_branch_cond_operands(cond: &mut BranchCond, state: &ConstState) -> bool {
    match cond {
        BranchCond::Truthy(cond) => replace_operand(cond, state),
        BranchCond::Compare { lhs, rhs, .. } => {
            let mut changed = false;
            changed |= replace_operand(lhs, state);
            changed |= replace_operand(rhs, state);
            changed
        }
    }
}

fn replace_operand(operand: &mut Operand, state: &ConstState) -> bool {
    let Operand::Reg(reg) = operand else {
        return false;
    };
    let ConstValue::Const(value) = const_value(state, &ConstKey::Reg(*reg)) else {
        return false;
    };
    *operand = Operand::Imm(value);
    true
}

fn fold_inst(inst: &mut Inst, state: &ConstState) -> bool {
    let Some(dst) = (match inst {
        Inst::Phi { dst, .. }
        | Inst::Move { dst, .. }
        | Inst::Load { dst, .. }
        | Inst::AddrOf { dst, .. }
        | Inst::Binary { dst, .. } => Some(*dst),
        Inst::Call { dst, .. } => *dst,
        Inst::Store { .. } | Inst::Zero { .. } => None,
    }) else {
        return false;
    };
    let ConstValue::Const(value) = const_value(state, &ConstKey::Reg(dst)) else {
        return false;
    };
    if matches!(
        inst,
        Inst::Load {
            dst: load_dst,
            src: LoadSource::Imm(load_value)
        } if *load_dst == dst && *load_value == value
    ) {
        return false;
    }
    *inst = Inst::Load {
        dst,
        src: LoadSource::Imm(value),
    };
    true
}

fn simplify_terminator(terminator: &mut Terminator) -> bool {
    let Terminator::Branch {
        cond,
        then_bb,
        else_bb,
    } = terminator
    else {
        return false;
    };
    let Some(cond) = const_branch_cond(cond) else {
        return false;
    };
    let target = if cond { then_bb } else { else_bb };
    *terminator = Terminator::Jump {
        target: target.clone(),
    };
    true
}

fn const_branch_cond(cond: &BranchCond) -> Option<bool> {
    match cond {
        BranchCond::Truthy(Operand::Imm(cond)) => Some(*cond != 0),
        BranchCond::Truthy(Operand::Reg(_)) => None,
        BranchCond::Compare {
            op,
            lhs: Operand::Imm(lhs),
            rhs: Operand::Imm(rhs),
        } => Some(fold_compare(*op, *lhs, *rhs)),
        BranchCond::Compare { .. } => None,
    }
}

fn fold_compare(op: CompareOp, lhs: i32, rhs: i32) -> bool {
    match op {
        CompareOp::Lt => lhs < rhs,
        CompareOp::Gt => lhs > rhs,
        CompareOp::Le => lhs <= rhs,
        CompareOp::Ge => lhs >= rhs,
        CompareOp::Eq => lhs == rhs,
        CompareOp::NotEq => lhs != rhs,
    }
}

fn merge_const_states(lhs: &ConstState, rhs: &ConstState) -> ConstState {
    let keys = lhs
        .keys()
        .chain(rhs.keys())
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    keys.into_iter()
        .filter_map(|key| {
            let value = merge_const_values(
                lhs.get(&key).copied().unwrap_or(ConstValue::Unknown),
                rhs.get(&key).copied().unwrap_or(ConstValue::Unknown),
            );
            (value != ConstValue::Unknown).then_some((key, value))
        })
        .collect()
}

fn merge_const_values(lhs: ConstValue, rhs: ConstValue) -> ConstValue {
    match (lhs, rhs) {
        (ConstValue::Unknown, value) | (value, ConstValue::Unknown) => value,
        (ConstValue::Const(lhs), ConstValue::Const(rhs)) if lhs == rhs => ConstValue::Const(lhs),
        _ => ConstValue::NonConst,
    }
}

fn transfer_const_inst(inst: &Inst, state: &mut ConstState) {
    match inst {
        Inst::Phi { .. } => {}
        Inst::Move { dst, src } => {
            let value = const_value(state, &ConstKey::Reg(*src));
            set_const_value(state, ConstKey::Reg(*dst), value);
        }
        Inst::Load { dst, src } => {
            let value = match src {
                LoadSource::Imm(value) => ConstValue::Const(*value),
                LoadSource::Address(Address::Object(object)) => {
                    const_value(state, &ConstKey::Object(object.clone()))
                }
                LoadSource::Address(Address::Mem(_))
                | LoadSource::Address(Address::Global(_))
                | LoadSource::Label(_) => ConstValue::NonConst,
            };
            set_const_value(state, ConstKey::Reg(*dst), value);
        }
        Inst::AddrOf { dst, .. } => {
            set_const_value(state, ConstKey::Reg(*dst), ConstValue::NonConst)
        }
        Inst::Store { dst, src } => transfer_store(dst, src, state),
        Inst::Zero { dst, size } => transfer_zero(dst, *size, state),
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
            set_const_value(state, ConstKey::Reg(*dst), value);
        }
        Inst::Call { dst, .. } => {
            kill_object_constants(state);
            if let Some(dst) = dst {
                set_const_value(state, ConstKey::Reg(*dst), ConstValue::NonConst);
            }
        }
    }
}

fn const_value(state: &ConstState, key: &ConstKey) -> ConstValue {
    state.get(key).copied().unwrap_or(match key {
        ConstKey::Reg(_) => ConstValue::Unknown,
        ConstKey::Object(_) => ConstValue::NonConst,
    })
}

fn set_const_value(state: &mut ConstState, key: ConstKey, value: ConstValue) {
    let value = match (&key, value) {
        (ConstKey::Object(_), ConstValue::Unknown) => ConstValue::NonConst,
        (_, value) => value,
    };
    if value == ConstValue::Unknown {
        state.remove(&key);
    } else {
        state.insert(key, value);
    }
}

fn transfer_store(dst: &Address, src: &Operand, state: &mut ConstState) {
    match dst {
        Address::Object(object) if object.size == 4 => {
            set_const_value(
                state,
                ConstKey::Object(object.clone()),
                const_operand_value(src, state),
            );
        }
        Address::Object(object) => {
            set_const_value(
                state,
                ConstKey::Object(object.clone()),
                ConstValue::NonConst,
            );
        }
        Address::Mem(_) => kill_object_constants(state),
        Address::Global(_) => {}
    }
}

fn transfer_zero(dst: &Address, size: usize, state: &mut ConstState) {
    match dst {
        Address::Object(object) if object.size == 4 && size == 4 => {
            set_const_value(
                state,
                ConstKey::Object(object.clone()),
                ConstValue::Const(0),
            );
        }
        Address::Object(object) => {
            set_const_value(
                state,
                ConstKey::Object(object.clone()),
                ConstValue::NonConst,
            );
        }
        Address::Mem(_) => kill_object_constants(state),
        Address::Global(_) => {}
    }
}

fn kill_object_constants(state: &mut ConstState) {
    for (key, value) in state.iter_mut() {
        if matches!(key, ConstKey::Object(_)) {
            *value = ConstValue::NonConst;
        }
    }
}

fn const_operand_value(operand: &Operand, state: &ConstState) -> ConstValue {
    match operand {
        Operand::Imm(value) => ConstValue::Const(*value),
        Operand::Reg(reg) => const_value(state, &ConstKey::Reg(*reg)),
    }
}

fn fold_binary(op: BinaryOp, lhs: i32, rhs: i32) -> Option<i32> {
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
