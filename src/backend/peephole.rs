use crate::backend::asm::{AsmInst, AsmProgram, Reg};

pub fn optimize_asm_program(mut program: AsmProgram) -> AsmProgram {
    for function in &mut program.functions {
        optimize_insts(&mut function.prologue);
        optimize_insts(&mut function.body);
    }
    program
}

fn optimize_insts(insts: &mut Vec<AsmInst>) {
    *insts = insts.drain(..).filter_map(optimize_inst).collect();
}

fn optimize_inst(inst: AsmInst) -> Option<AsmInst> {
    match inst {
        AsmInst::Mv { rd, rs } => copy_inst(rd, rs),
        AsmInst::Addi { rd, rs, imm }
        | AsmInst::Ori { rd, rs, imm }
        | AsmInst::Xori { rd, rs, imm }
        | AsmInst::Slli { rd, rs, imm }
        | AsmInst::Srli { rd, rs, imm }
        | AsmInst::Srai { rd, rs, imm }
            if imm == 0 =>
        {
            copy_inst(rd, rs)
        }
        AsmInst::Add {
            rd,
            rs1: Reg::Zero,
            rs2,
        }
        | AsmInst::Or {
            rd,
            rs1: Reg::Zero,
            rs2,
        }
        | AsmInst::Xor {
            rd,
            rs1: Reg::Zero,
            rs2,
        } => copy_inst(rd, rs2),
        AsmInst::Add {
            rd,
            rs1,
            rs2: Reg::Zero,
        }
        | AsmInst::Sub {
            rd,
            rs1,
            rs2: Reg::Zero,
        }
        | AsmInst::Or {
            rd,
            rs1,
            rs2: Reg::Zero,
        }
        | AsmInst::Xor {
            rd,
            rs1,
            rs2: Reg::Zero,
        } => copy_inst(rd, rs1),
        inst => Some(inst),
    }
}

fn copy_inst(rd: Reg, rs: Reg) -> Option<AsmInst> {
    (rd != rs).then_some(AsmInst::Mv { rd, rs })
}
