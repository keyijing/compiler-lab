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
    if let Some((dst, value)) = const_result(&inst) {
        *changed = true;
        return Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        };
    }

    match inst {
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Reg(src),
            rhs: Operand::Imm(imm),
        } if is_left_identity(op, imm) => {
            *changed = true;
            Inst::Move { dst, src }
        }
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Imm(imm),
            rhs: Operand::Reg(src),
        } if is_right_identity(op, imm) => {
            *changed = true;
            Inst::Move { dst, src }
        }
        inst => inst,
    }
}

fn const_result(inst: &Inst) -> Option<(VirtualReg, i32)> {
    let (dst, op, imm) = match inst {
        Inst::Binary {
            op,
            dst,
            lhs: Operand::Reg(_),
            rhs: Operand::Imm(imm),
        }
        | Inst::Binary {
            op,
            dst,
            lhs: Operand::Imm(imm),
            rhs: Operand::Reg(_),
        } => (*dst, *op, *imm),
        _ => return None,
    };

    match (op, imm) {
        (BinaryOp::Mul, 0) | (BinaryOp::And, 0) => Some((dst, 0)),
        (BinaryOp::Or, -1) => Some((dst, -1)),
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
