use koopa::ir::BasicBlock;

use crate::backend::asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg};
use crate::backend::error::BackendError;
use crate::backend::frame::{FrameInfo, layout_frame};
use crate::backend::lir::{
    Address, BinaryOp, LoadSource, LoweredBlock, LoweredData, LoweredFunction, LoweredGlobal,
    LoweredInst, LoweredProgram, Mem, Operand, Section, StoreDest, VirtualReg,
};

const ARG_REGS: [Reg; 8] = [
    Reg::A0,
    Reg::A1,
    Reg::A2,
    Reg::A3,
    Reg::A4,
    Reg::A5,
    Reg::A6,
    Reg::A7,
];

pub fn emit_asm_program(program: LoweredProgram) -> Result<AsmProgram, BackendError> {
    Ok(AsmProgram {
        globals: program.globals.into_iter().map(emit_global).collect(),
        functions: program
            .functions
            .into_iter()
            .map(emit_function)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn emit_global(global: LoweredGlobal) -> AsmGlobal {
    AsmGlobal {
        section: emit_section(global.section),
        align: global.align,
        label: global.label,
        data: global.data.into_iter().map(emit_data).collect(),
    }
}

fn emit_function(function: LoweredFunction) -> Result<AsmFunction, BackendError> {
    let frame = layout_frame(&function)?;
    let exit_label = format!(".L{}_exit", function.label);

    let mut prologue = Vec::new();
    if frame.size != 0 {
        emit_adjust_sp(&mut prologue, -frame.size);
    }
    if let Some(slot) = frame.ra_slot {
        emit_store_stack(&mut prologue, Reg::Ra, slot.offset);
    }
    for (index, param) in function.params.iter().copied().enumerate() {
        if index < ARG_REGS.len() {
            store_phys_to_vreg(&frame, &mut prologue, ARG_REGS[index], param)?;
        } else {
            emit_load_stack(
                &mut prologue,
                Reg::T0,
                frame.size + ((index - ARG_REGS.len()) as i32) * 4,
            );
            store_phys_to_vreg(&frame, &mut prologue, Reg::T0, param)?;
        }
    }

    let blocks = function
        .blocks
        .into_iter()
        .map(|block| emit_block(block, &frame, &exit_label))
        .collect::<Result<Vec<_>, _>>()?;

    let mut epilogue = Vec::new();
    if let Some(slot) = frame.ra_slot {
        emit_load_stack(&mut epilogue, Reg::Ra, slot.offset);
    }
    if frame.size != 0 {
        emit_adjust_sp(&mut epilogue, frame.size);
    }
    epilogue.push(AsmInst::Ret);

    Ok(AsmFunction {
        label: function.label,
        prologue,
        blocks,
        epilogue_label: exit_label,
        epilogue,
    })
}

fn emit_block(
    block: LoweredBlock,
    frame: &FrameInfo,
    exit_label: &str,
) -> Result<AsmBlock, BackendError> {
    let mut insts = Vec::new();
    for inst in block.insts {
        emit_inst(inst, frame, exit_label, &mut insts)?;
    }
    Ok(AsmBlock {
        label: emit_block_id(block.label),
        insts,
    })
}

fn emit_inst(
    inst: LoweredInst,
    frame: &FrameInfo,
    exit_label: &str,
    out: &mut Vec<AsmInst>,
) -> Result<(), BackendError> {
    match inst {
        LoweredInst::Load { dst, src } => {
            load_source_value(frame, out, &src, Reg::T0)?;
            store_phys_to_vreg(frame, out, Reg::T0, dst)
        }
        LoweredInst::AddrOf { dst, src } => {
            load_object_addr(frame, out, &src, Reg::T0)?;
            store_phys_to_vreg(frame, out, Reg::T0, dst)
        }
        LoweredInst::Move { dst, src } => {
            load_vreg(frame, out, src, Reg::T0)?;
            store_phys_to_vreg(frame, out, Reg::T0, dst)
        }
        LoweredInst::Store { dst, src } => {
            load_operand(frame, out, &src, Reg::T0)?;
            store_to_dest(frame, out, &dst, Reg::T0)
        }
        LoweredInst::Binary { op, dst, lhs, rhs } => {
            load_operand(frame, out, &lhs, Reg::T0)?;
            load_operand(frame, out, &rhs, Reg::T1)?;
            emit_binary(op, out);
            store_phys_to_vreg(frame, out, Reg::T0, dst)
        }
        LoweredInst::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            load_operand(frame, out, &cond, Reg::T0)?;
            out.push(AsmInst::Bnez {
                rs: Reg::T0,
                label: emit_block_id(then_bb),
            });
            out.push(AsmInst::J {
                label: emit_block_id(else_bb),
            });
            Ok(())
        }
        LoweredInst::Jump { target } => {
            out.push(AsmInst::J {
                label: emit_block_id(target),
            });
            Ok(())
        }
        LoweredInst::Call { dst, callee, args } => {
            for (index, arg) in args.iter().enumerate().take(ARG_REGS.len()) {
                load_operand(frame, out, arg, ARG_REGS[index])?;
            }
            for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                load_operand(frame, out, arg, Reg::T0)?;
                emit_store_stack(
                    out,
                    Reg::T0,
                    frame.outgoing_arg_offset(index - ARG_REGS.len()),
                );
            }
            out.push(AsmInst::Call { label: callee });
            if let Some(dst) = dst {
                store_phys_to_vreg(frame, out, Reg::A0, dst)?;
            }
            Ok(())
        }
        LoweredInst::Ret { value } => {
            if let Some(value) = value.as_ref() {
                load_operand(frame, out, value, Reg::A0)?;
            }
            out.push(AsmInst::J {
                label: exit_label.to_string(),
            });
            Ok(())
        }
    }
}

fn emit_binary(op: BinaryOp, out: &mut Vec<AsmInst>) {
    match op {
        BinaryOp::Add => out.push(AsmInst::Add {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Sub => out.push(AsmInst::Sub {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Mul => out.push(AsmInst::Mul {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Div => out.push(AsmInst::Div {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Mod => out.push(AsmInst::Rem {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::And => out.push(AsmInst::And {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Or => out.push(AsmInst::Or {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Xor => out.push(AsmInst::Xor {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Shl => out.push(AsmInst::Sll {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Shr => out.push(AsmInst::Srl {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Sar => out.push(AsmInst::Sra {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Lt => out.push(AsmInst::Slt {
            rd: Reg::T0,
            rs1: Reg::T0,
            rs2: Reg::T1,
        }),
        BinaryOp::Gt => out.push(AsmInst::Slt {
            rd: Reg::T0,
            rs1: Reg::T1,
            rs2: Reg::T0,
        }),
        BinaryOp::Eq => {
            out.push(AsmInst::Xor {
                rd: Reg::T0,
                rs1: Reg::T0,
                rs2: Reg::T1,
            });
            out.push(AsmInst::Seqz {
                rd: Reg::T0,
                rs: Reg::T0,
            });
        }
        BinaryOp::NotEq => {
            out.push(AsmInst::Xor {
                rd: Reg::T0,
                rs1: Reg::T0,
                rs2: Reg::T1,
            });
            out.push(AsmInst::Snez {
                rd: Reg::T0,
                rs: Reg::T0,
            });
        }
        BinaryOp::Le => {
            out.push(AsmInst::Slt {
                rd: Reg::T0,
                rs1: Reg::T1,
                rs2: Reg::T0,
            });
            out.push(AsmInst::Xori {
                rd: Reg::T0,
                rs: Reg::T0,
                imm: 1,
            });
        }
        BinaryOp::Ge => {
            out.push(AsmInst::Slt {
                rd: Reg::T0,
                rs1: Reg::T0,
                rs2: Reg::T1,
            });
            out.push(AsmInst::Xori {
                rd: Reg::T0,
                rs: Reg::T0,
                imm: 1,
            });
        }
    }
}

fn load_operand(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    target: Reg,
) -> Result<(), BackendError> {
    match operand {
        Operand::Reg(reg) => load_vreg(frame, out, *reg, target),
        Operand::Imm(value) => {
            out.push(AsmInst::Li {
                rd: target,
                imm: *value,
            });
            Ok(())
        }
    }
}

fn load_label(out: &mut Vec<AsmInst>, label: &str, target: Reg) -> Result<(), BackendError> {
    out.push(AsmInst::La {
        rd: target,
        label: label.to_string(),
    });
    Ok(())
}

fn load_object_addr(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    object: &crate::backend::lir::Object,
    target: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .object_slots
        .get(object)
        .copied()
        .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
    emit_stack_addr(out, target, slot.offset);
    Ok(())
}

fn load_source_value(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    source: &LoadSource,
    target: Reg,
) -> Result<(), BackendError> {
    match source {
        LoadSource::Imm(value) => {
            out.push(AsmInst::Li {
                rd: target,
                imm: *value,
            });
            Ok(())
        }
        LoadSource::Address(address) => load_address_value(frame, out, address, target),
        LoadSource::Label(label) => load_label(out, label, target),
    }
}

fn load_object_value(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    object: &crate::backend::lir::Object,
    target: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .object_slots
        .get(object)
        .copied()
        .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
    emit_load_stack(out, target, slot.offset);
    Ok(())
}

fn load_address_value(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    address: &Address,
    target: Reg,
) -> Result<(), BackendError> {
    match address {
        Address::Mem(mem) => {
            load_mem_addr(frame, out, mem, Reg::T1)?;
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: Reg::T1,
            });
            Ok(())
        }
        Address::Object(object) => load_object_value(frame, out, object, target),
    }
}

fn load_mem_addr(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    target: Reg,
) -> Result<(), BackendError> {
    load_vreg(frame, out, mem.base, target)?;
    if mem.offset != 0 {
        emit_add_imm(out, target, target, mem.offset);
    }
    Ok(())
}

fn store_to_dest(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    dst: &StoreDest,
    src: Reg,
) -> Result<(), BackendError> {
    match dst {
        Address::Mem(mem) => {
            load_mem_addr(frame, out, mem, Reg::T1)?;
            out.push(AsmInst::Sw {
                rs: src,
                offset: 0,
                base: Reg::T1,
            });
            Ok(())
        }
        Address::Object(object) => {
            let slot = frame
                .object_slots
                .get(object)
                .copied()
                .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
            emit_store_stack(out, src, slot.offset);
            Ok(())
        }
    }
}

fn load_vreg(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    reg: VirtualReg,
    target: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .reg_slots
        .get(&reg)
        .copied()
        .ok_or_else(|| BackendError::lowering(format!("missing spill slot for `{reg}`")))?;
    emit_load_stack(out, target, slot.offset);
    Ok(())
}

fn store_phys_to_vreg(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    src: Reg,
    reg: VirtualReg,
) -> Result<(), BackendError> {
    let slot = frame
        .reg_slots
        .get(&reg)
        .copied()
        .ok_or_else(|| BackendError::lowering(format!("missing spill slot for `{reg}`")))?;
    emit_store_stack(out, src, slot.offset);
    Ok(())
}

fn emit_adjust_sp(out: &mut Vec<AsmInst>, delta: i32) {
    emit_add_imm(out, Reg::Sp, Reg::Sp, delta);
}

fn emit_stack_addr(out: &mut Vec<AsmInst>, rd: Reg, offset: i32) {
    emit_add_imm(out, rd, Reg::Sp, offset);
}

fn emit_add_imm(out: &mut Vec<AsmInst>, rd: Reg, rs: Reg, imm: i32) {
    if fits_i12(imm) {
        out.push(AsmInst::Addi { rd, rs, imm });
    } else {
        let scratch = choose_scratch(&[rd, rs]);
        out.push(AsmInst::Li { rd: scratch, imm });
        out.push(AsmInst::Add {
            rd,
            rs1: rs,
            rs2: scratch,
        });
    }
}

fn emit_load_stack(out: &mut Vec<AsmInst>, rd: Reg, offset: i32) {
    if fits_i12(offset) {
        out.push(AsmInst::Lw {
            rd,
            offset,
            base: Reg::Sp,
        });
    } else {
        let scratch = choose_scratch(&[rd]);
        emit_stack_addr(out, scratch, offset);
        out.push(AsmInst::Lw {
            rd,
            offset: 0,
            base: scratch,
        });
    }
}

fn emit_store_stack(out: &mut Vec<AsmInst>, rs: Reg, offset: i32) {
    if fits_i12(offset) {
        out.push(AsmInst::Sw {
            rs,
            offset,
            base: Reg::Sp,
        });
    } else {
        let scratch = choose_scratch(&[rs]);
        emit_stack_addr(out, scratch, offset);
        out.push(AsmInst::Sw {
            rs,
            offset: 0,
            base: scratch,
        });
    }
}

fn choose_scratch(excluded: &[Reg]) -> Reg {
    [Reg::T0, Reg::T1, Reg::T2]
        .into_iter()
        .find(|reg| !excluded.contains(reg))
        .expect("at least one temporary register must be available")
}

fn fits_i12(value: i32) -> bool {
    (-2048..=2047).contains(&value)
}

fn emit_data(data: LoweredData) -> AsmData {
    match data {
        LoweredData::Word(value) => AsmData::Word(value),
        LoweredData::Zero(size) => AsmData::Zero(size),
    }
}

fn emit_section(section: Section) -> crate::backend::asm::Section {
    match section {
        Section::Data => crate::backend::asm::Section::Data,
        Section::Bss => crate::backend::asm::Section::Bss,
    }
}

fn emit_block_id(block_id: BasicBlock) -> String {
    let raw = format!("{block_id:?}");
    let mut label = String::from(".Lbb_");
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            label.push(ch);
        } else {
            label.push('_');
        }
    }
    label
}
