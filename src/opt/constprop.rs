use std::collections::HashMap;

use crate::ir::{
    BlockPosition, ConstState, ConstValue, Dataflow, Function, Inst, InstPosition, LoadSource,
    Operand, Program, Terminator, analyze_dataflow, fold_binary,
};

pub(super) fn propagate_constants(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let dataflow =
            analyze_dataflow(function).expect("constant propagation requires a valid CFG");
        changed |= propagate_function_constants(function, &dataflow);
    }
    changed
}

fn propagate_function_constants(function: &mut Function, dataflow: &Dataflow) -> bool {
    let mut changed = false;
    let labels = function
        .block_labels()
        .into_iter()
        .map(|(label, index)| (label.to_string(), index))
        .collect::<HashMap<_, _>>();

    for (block_index, block) in function.blocks.iter_mut().enumerate() {
        for (inst_index, inst) in block.insts.iter_mut().enumerate() {
            let position = InstPosition(block_index, inst_index);
            let Some(inst_dataflow) = dataflow.insts.get(&position) else {
                continue;
            };
            changed |= replace_inst_operands(inst, &inst_dataflow.const_before, &labels, dataflow);
            changed |= fold_inst(inst);
        }

        if let Some(terminator) = &mut block.terminator {
            let state = dataflow
                .blocks
                .get(&BlockPosition(block_index))
                .map(|block_dataflow| block_dataflow.output.constants.clone())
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
    dataflow: &Dataflow,
) -> bool {
    match inst {
        Inst::Phi { incoming, .. } => {
            let mut changed = false;
            for incoming in incoming {
                let Some(predecessor_index) = labels.get(&incoming.pred).copied() else {
                    continue;
                };
                let Some(predecessor) = dataflow.blocks.get(&BlockPosition(predecessor_index))
                else {
                    continue;
                };
                changed |= replace_operand(&mut incoming.value, &predecessor.output.constants);
            }
            changed
        }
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
        Terminator::Branch { cond, .. } => replace_operand(cond, state),
        Terminator::Jump { .. } => false,
        Terminator::Ret { value } => value
            .as_mut()
            .map(|value| replace_operand(value, state))
            .unwrap_or(false),
    }
}

fn replace_operand(operand: &mut Operand, state: &ConstState) -> bool {
    let Operand::Reg(reg) = operand else {
        return false;
    };
    let ConstValue::Const(value) = state.value(*reg) else {
        return false;
    };
    *operand = Operand::Imm(value);
    true
}

fn fold_inst(inst: &mut Inst) -> bool {
    let Inst::Binary { op, dst, lhs, rhs } = inst else {
        return false;
    };
    let Operand::Imm(lhs) = lhs else {
        return false;
    };
    let Operand::Imm(rhs) = rhs else {
        return false;
    };
    let Some(value) = fold_binary(*op, *lhs, *rhs) else {
        return false;
    };
    *inst = Inst::Load {
        dst: *dst,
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
    let Operand::Imm(cond) = cond else {
        return false;
    };
    let target = if *cond != 0 { then_bb } else { else_bb };
    *terminator = Terminator::Jump {
        target: target.clone(),
    };
    true
}
