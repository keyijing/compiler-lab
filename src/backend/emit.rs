use std::collections::HashMap;

use crate::backend::asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg};
use crate::backend::error::BackendError;
use crate::backend::frame::{FrameInfo, layout_frame};
use crate::backend::regalloc::{AllocatedProgram, FunctionAllocation, RegLocation};
use crate::ir::{
    Address, BinaryOp, Block, Data, Function, Global, Inst, LoadSource, Mem, Object, Operand,
    Program, Section, StoreDest, VirtualReg,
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

type PhiCopies = HashMap<(String, String), Vec<(VirtualReg, Operand)>>;

pub fn emit_asm_program(
    program: &Program,
    allocations: &AllocatedProgram,
) -> Result<AsmProgram, BackendError> {
    Ok(AsmProgram {
        globals: program.globals.iter().map(emit_global).collect(),
        functions: program
            .functions
            .iter()
            .map(|function| {
                let allocation = allocations.functions.get(&function.label).ok_or_else(|| {
                    BackendError::lowering(format!(
                        "missing register allocation for function `{}`",
                        function.label
                    ))
                })?;
                emit_function(function, allocation)
            })
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn emit_global(global: &Global) -> AsmGlobal {
    AsmGlobal {
        section: match global.section {
            Section::Data => crate::backend::asm::Section::Data,
            Section::Bss => crate::backend::asm::Section::Bss,
        },
        align: global.align,
        label: global.label.clone(),
        data: global
            .data
            .iter()
            .map(|data| match data {
                Data::Word(value) => AsmData::Word(*value),
                Data::Zero(size) => AsmData::Zero(*size),
            })
            .collect(),
    }
}

fn emit_function(
    function: &Function,
    allocation: &FunctionAllocation,
) -> Result<AsmFunction, BackendError> {
    let frame = layout_frame(function, allocation)?;
    let exit_label = format!(".L{}_exit", function.label);
    let phi_copies = collect_phi_copies(function);

    let mut prologue = Vec::new();
    if frame.size != 0 {
        emit_add_imm(&mut prologue, Reg::Sp, Reg::Sp, -frame.size);
    }
    if let Some(slot) = frame.ra_slot {
        emit_store_stack(&mut prologue, Reg::Ra, slot.offset);
    }
    for reg in &allocation.used_callee_saved {
        let slot = frame
            .saved_reg_slots
            .get(reg)
            .copied()
            .ok_or_else(|| BackendError::lowering("missing saved-register stack slot"))?;
        emit_store_stack(&mut prologue, *reg, slot.offset);
    }
    for (index, param) in function.params.iter().copied().enumerate() {
        if index < ARG_REGS.len() {
            write_phys_to_vreg(&frame, allocation, &mut prologue, ARG_REGS[index], param)?;
        } else {
            emit_load_stack(
                &mut prologue,
                Reg::T0,
                frame.size + ((index - ARG_REGS.len()) as i32) * 4,
            );
            write_phys_to_vreg(&frame, allocation, &mut prologue, Reg::T0, param)?;
        }
    }

    let blocks = function
        .blocks
        .iter()
        .map(|block| emit_block(block, &frame, allocation, &phi_copies, &exit_label))
        .collect::<Result<Vec<_>, _>>()?;

    let mut epilogue = Vec::new();
    for reg in allocation.used_callee_saved.iter().rev() {
        let slot = frame
            .saved_reg_slots
            .get(reg)
            .copied()
            .ok_or_else(|| BackendError::lowering("missing saved-register stack slot"))?;
        emit_load_stack(&mut epilogue, *reg, slot.offset);
    }
    if let Some(slot) = frame.ra_slot {
        emit_load_stack(&mut epilogue, Reg::Ra, slot.offset);
    }
    if frame.size != 0 {
        emit_add_imm(&mut epilogue, Reg::Sp, Reg::Sp, frame.size);
    }
    epilogue.push(AsmInst::Ret);

    Ok(AsmFunction {
        label: function.label.clone(),
        prologue,
        blocks,
        epilogue_label: exit_label,
        epilogue,
    })
}

fn emit_block(
    block: &Block,
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    phi_copies: &PhiCopies,
    exit_label: &str,
) -> Result<AsmBlock, BackendError> {
    let mut insts = Vec::new();
    for inst in &block.insts {
        emit_inst(
            inst,
            &block.label,
            frame,
            allocation,
            phi_copies,
            exit_label,
            &mut insts,
        )?;
    }
    Ok(AsmBlock {
        label: block.label.clone(),
        insts,
    })
}

fn emit_inst(
    inst: &Inst,
    block_label: &str,
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    phi_copies: &PhiCopies,
    exit_label: &str,
    out: &mut Vec<AsmInst>,
) -> Result<(), BackendError> {
    match inst {
        Inst::Phi { .. } => Ok(()),
        Inst::Load { dst, src } => {
            load_source_value(frame, allocation, out, src, Reg::T0)?;
            write_phys_to_vreg(frame, allocation, out, Reg::T0, *dst)
        }
        Inst::AddrOf { dst, src } => {
            load_object_addr(frame, out, src, Reg::T0)?;
            write_phys_to_vreg(frame, allocation, out, Reg::T0, *dst)
        }
        Inst::Store { dst, src } => {
            load_operand(frame, allocation, out, src, Reg::T0)?;
            store_to_dest(frame, allocation, out, dst, Reg::T0)
        }
        Inst::Binary { op, dst, lhs, rhs } => {
            load_operand(frame, allocation, out, lhs, Reg::T0)?;
            load_operand(frame, allocation, out, rhs, Reg::T1)?;
            emit_binary(*op, out);
            write_phys_to_vreg(frame, allocation, out, Reg::T0, *dst)
        }
        Inst::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            if has_phi_copies(phi_copies, block_label, then_bb)
                || has_phi_copies(phi_copies, block_label, else_bb)
            {
                return Err(BackendError::lowering(
                    "phi copies on conditional edges require edge splitting",
                ));
            }
            load_operand(frame, allocation, out, cond, Reg::T0)?;
            out.push(AsmInst::Bnez {
                rs: Reg::T0,
                label: then_bb.clone(),
            });
            out.push(AsmInst::J {
                label: else_bb.clone(),
            });
            Ok(())
        }
        Inst::Jump { target } => {
            emit_phi_copies(frame, allocation, out, phi_copies, block_label, target)?;
            out.push(AsmInst::J {
                label: target.clone(),
            });
            Ok(())
        }
        Inst::Call { dst, callee, args } => {
            for (index, arg) in args.iter().enumerate().take(ARG_REGS.len()) {
                load_operand(frame, allocation, out, arg, ARG_REGS[index])?;
            }
            for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                load_operand(frame, allocation, out, arg, Reg::T0)?;
                emit_store_stack(out, Reg::T0, ((index - ARG_REGS.len()) as i32) * 4);
            }
            out.push(AsmInst::Call {
                label: callee.clone(),
            });
            if let Some(dst) = dst {
                write_phys_to_vreg(frame, allocation, out, Reg::A0, *dst)?;
            }
            Ok(())
        }
        Inst::Ret { value } => {
            if let Some(value) = value.as_ref() {
                load_operand(frame, allocation, out, value, Reg::A0)?;
            }
            out.push(AsmInst::J {
                label: exit_label.to_string(),
            });
            Ok(())
        }
    }
}

fn collect_phi_copies(function: &Function) -> PhiCopies {
    let mut copies = PhiCopies::new();
    for block in &function.blocks {
        for inst in &block.insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };
            for incoming in incoming {
                copies
                    .entry((incoming.pred.clone(), block.label.clone()))
                    .or_default()
                    .push((*dst, incoming.value.clone()));
            }
        }
    }
    copies
}

fn has_phi_copies(copies: &PhiCopies, pred: &str, target: &str) -> bool {
    copies
        .get(&(pred.to_string(), target.to_string()))
        .is_some_and(|copies| !copies.is_empty())
}

fn emit_phi_copies(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    copies: &PhiCopies,
    pred: &str,
    target: &str,
) -> Result<(), BackendError> {
    let Some(edge_copies) = copies.get(&(pred.to_string(), target.to_string())) else {
        return Ok(());
    };
    for (dst, src) in edge_copies {
        load_operand(frame, allocation, out, src, Reg::T0)?;
        write_phys_to_vreg(frame, allocation, out, Reg::T0, *dst)?;
    }
    Ok(())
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
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    target: Reg,
) -> Result<(), BackendError> {
    match operand {
        Operand::Reg(reg) => read_vreg_to_phys(frame, allocation, out, *reg, target),
        Operand::Imm(value) => {
            out.push(AsmInst::Li {
                rd: target,
                imm: *value,
            });
            Ok(())
        }
    }
}

fn load_object_addr(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    object: &Object,
    target: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .object_slots
        .get(object)
        .copied()
        .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
    emit_add_imm(out, target, Reg::Sp, slot.offset);
    Ok(())
}

fn load_source_value(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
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
        LoadSource::Address(address) => load_address_value(frame, allocation, out, address, target),
        LoadSource::Label(label) => {
            out.push(AsmInst::La {
                rd: target,
                label: label.clone(),
            });
            Ok(())
        }
    }
}

fn load_object_value(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    object: &Object,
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
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    address: &Address,
    target: Reg,
) -> Result<(), BackendError> {
    match address {
        Address::Mem(mem) => {
            load_mem_addr(frame, allocation, out, mem, Reg::T1)?;
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: Reg::T1,
            });
            Ok(())
        }
        Address::Object(object) => load_object_value(frame, out, object, target),
        Address::Global(label) => {
            out.push(AsmInst::La {
                rd: Reg::T1,
                label: label.clone(),
            });
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: Reg::T1,
            });
            Ok(())
        }
    }
}

fn load_mem_addr(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    target: Reg,
) -> Result<(), BackendError> {
    read_vreg_to_phys(frame, allocation, out, mem.base, target)?;
    if mem.offset != 0 {
        emit_add_imm(out, target, target, mem.offset);
    }
    Ok(())
}

fn store_to_dest(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    dst: &StoreDest,
    src: Reg,
) -> Result<(), BackendError> {
    match dst {
        Address::Mem(mem) => {
            load_mem_addr(frame, allocation, out, mem, Reg::T1)?;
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
        Address::Global(label) => {
            out.push(AsmInst::La {
                rd: Reg::T1,
                label: label.clone(),
            });
            out.push(AsmInst::Sw {
                rs: src,
                offset: 0,
                base: Reg::T1,
            });
            Ok(())
        }
    }
}

fn read_vreg_to_phys(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    reg: VirtualReg,
    target: Reg,
) -> Result<(), BackendError> {
    match allocation.location(reg)? {
        RegLocation::Phys(source) => {
            if source != target {
                out.push(AsmInst::Mv {
                    rd: target,
                    rs: source,
                });
            }
            Ok(())
        }
        RegLocation::Spill => {
            let slot =
                frame.reg_slots.get(&reg).copied().ok_or_else(|| {
                    BackendError::lowering(format!("missing spill slot for `{reg}`"))
                })?;
            emit_load_stack(out, target, slot.offset);
            Ok(())
        }
    }
}

fn write_phys_to_vreg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    src: Reg,
    reg: VirtualReg,
) -> Result<(), BackendError> {
    match allocation.location(reg)? {
        RegLocation::Phys(dst) => {
            if dst != src {
                out.push(AsmInst::Mv { rd: dst, rs: src });
            }
            Ok(())
        }
        RegLocation::Spill => {
            let slot =
                frame.reg_slots.get(&reg).copied().ok_or_else(|| {
                    BackendError::lowering(format!("missing spill slot for `{reg}`"))
                })?;
            emit_store_stack(out, src, slot.offset);
            Ok(())
        }
    }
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
        emit_add_imm(out, scratch, Reg::Sp, offset);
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
        emit_add_imm(out, scratch, Reg::Sp, offset);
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
