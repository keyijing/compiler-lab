use crate::ir::{BinaryOp, Inst, LoadSource, Operand, Program, VirtualReg};

pub(super) fn simplify_instructions(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        for block in &mut function.blocks {
            let old_insts = std::mem::take(&mut block.insts);
            block.insts = old_insts
                .into_iter()
                .map(|inst| simplify_inst(inst, &mut changed))
                .collect();
        }
    }
    changed
}

fn simplify_inst(inst: Inst, changed: &mut bool) -> Inst {
    if let Some((dst, src)) = same_result(&inst) {
        *changed = true;
        return Inst::Move { dst, src };
    }

    if let Some((dst, value)) = const_result(&inst) {
        *changed = true;
        return Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        };
    }

    if let Some(inst) = negated_result(&inst) {
        *changed = true;
        return inst;
    }

    inst
}

fn same_result(inst: &Inst) -> Option<(VirtualReg, VirtualReg)> {
    match inst {
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Reg(lhs),
            rhs: Operand::Reg(rhs),
        } if lhs == rhs && matches!(*op, BinaryOp::And | BinaryOp::Or) => Some((*dst, *lhs)),
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Reg(src),
            rhs: Operand::Imm(imm),
        } if is_left_identity(*op, *imm) => Some((*dst, *src)),
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Imm(imm),
            rhs: Operand::Reg(src),
        } if is_right_identity(*op, *imm) => Some((*dst, *src)),
        Inst::Binary {
            op: BinaryOp::Mod,
            dst,
            lhs: Operand::Reg(src),
            rhs: Operand::Imm(0),
        } => Some((*dst, *src)),
        _ => None,
    }
}

fn is_left_identity(op: BinaryOp, imm: i32) -> bool {
    matches!(
        (op, imm),
        (BinaryOp::Add, 0)
            | (BinaryOp::Sub, 0)
            | (BinaryOp::Mul, 1)
            | (BinaryOp::Div, 1)
            | (BinaryOp::And, -1)
            | (BinaryOp::Or, 0)
            | (BinaryOp::Xor, 0)
            | (BinaryOp::Shl, 0)
            | (BinaryOp::Shr, 0)
            | (BinaryOp::Sar, 0)
    )
}

fn is_right_identity(op: BinaryOp, imm: i32) -> bool {
    matches!(
        (op, imm),
        (BinaryOp::Add, 0)
            | (BinaryOp::Mul, 1)
            | (BinaryOp::And, -1)
            | (BinaryOp::Or, 0)
            | (BinaryOp::Xor, 0)
    )
}

fn const_result(inst: &Inst) -> Option<(VirtualReg, i32)> {
    if let Inst::Binary {
        op,
        dst,
        lhs: Operand::Reg(lhs),
        rhs: Operand::Reg(rhs),
    } = inst
    {
        if lhs == rhs {
            return match *op {
                BinaryOp::Sub | BinaryOp::Xor | BinaryOp::Lt | BinaryOp::Gt | BinaryOp::NotEq => {
                    Some((*dst, 0))
                }
                BinaryOp::Le | BinaryOp::Ge | BinaryOp::Eq => Some((*dst, 1)),
                BinaryOp::Add
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Mod
                | BinaryOp::And
                | BinaryOp::Or
                | BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::Sar => None,
            };
        }
    }

    match inst {
        Inst::Binary {
            op: BinaryOp::Div,
            dst,
            lhs: Operand::Imm(0),
            ..
        } => Some((*dst, 0)),
        Inst::Binary {
            op: BinaryOp::Div,
            dst,
            rhs: Operand::Imm(0),
            ..
        } => Some((*dst, -1)),
        Inst::Binary {
            op: BinaryOp::Mod,
            dst,
            lhs: Operand::Imm(value),
            rhs: Operand::Imm(0),
        } => Some((*dst, *value)),
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Reg(_),
            rhs: Operand::Imm(imm),
        } => match (*op, *imm) {
            (BinaryOp::Mul, 0) | (BinaryOp::And, 0) => Some((*dst, 0)),
            (BinaryOp::Mod, 1 | -1) => Some((*dst, 0)),
            (BinaryOp::Or, -1) => Some((*dst, -1)),
            _ => None,
        },
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Imm(imm),
            rhs: Operand::Reg(_),
        } => match (*op, *imm) {
            (BinaryOp::Mul, 0) | (BinaryOp::And, 0) => Some((*dst, 0)),
            (BinaryOp::Or, -1) => Some((*dst, -1)),
            _ => None,
        },
        _ => None,
    }
}

fn negated_result(inst: &Inst) -> Option<Inst> {
    let Inst::Binary { op, dst, lhs, rhs } = inst else {
        return None;
    };

    let src = match (op, lhs, rhs) {
        (BinaryOp::Mul, Operand::Reg(src), Operand::Imm(-1))
        | (BinaryOp::Mul, Operand::Imm(-1), Operand::Reg(src))
        | (BinaryOp::Div, Operand::Reg(src), Operand::Imm(-1)) => *src,
        _ => return None,
    };

    Some(Inst::Binary {
        op: BinaryOp::Sub,
        dst: *dst,
        lhs: Operand::Imm(0),
        rhs: Operand::Reg(src),
    })
}
