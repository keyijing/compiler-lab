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
            let dst = vreg_write_dst(allocation, param)?;
            emit_load_stack(
                &mut prologue,
                dst,
                frame.size + ((index - ARG_REGS.len()) as i32) * 4,
            );
            write_phys_to_vreg(&frame, allocation, &mut prologue, dst, param)?;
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
            let phys_dst = vreg_write_dst(allocation, *dst)?;
            load_source_value(frame, allocation, out, src, phys_dst)?;
            write_phys_to_vreg(frame, allocation, out, phys_dst, *dst)
        }
        Inst::AddrOf { dst, src } => {
            let phys_dst = vreg_write_dst(allocation, *dst)?;
            load_object_addr(frame, out, src, phys_dst)?;
            write_phys_to_vreg(frame, allocation, out, phys_dst, *dst)
        }
        Inst::Store { dst, src } => {
            let src = load_operand(frame, allocation, out, src, None)?;
            store_to_dest(frame, allocation, out, dst, src)
        }
        Inst::Binary { op, dst, lhs, rhs } => {
            emit_binary_inst(frame, allocation, out, *op, *dst, lhs, rhs)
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
            let cond = load_operand(frame, allocation, out, cond, None)?;
            out.push(AsmInst::Bnez {
                rs: cond,
                label: then_bb.clone(),
            });
            out.push(AsmInst::J {
                label: else_bb.clone(),
            });
            Ok(())
        }
        Inst::Jump { target: jump_dst } => {
            emit_phi_copies(frame, allocation, out, phi_copies, block_label, jump_dst)?;
            out.push(AsmInst::J {
                label: jump_dst.clone(),
            });
            Ok(())
        }
        Inst::Call { dst, callee, args } => {
            for (index, arg) in args.iter().enumerate().take(ARG_REGS.len()) {
                load_operand_into(frame, allocation, out, arg, ARG_REGS[index])?;
            }
            for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                let arg = load_operand(frame, allocation, out, arg, None)?;
                emit_store_stack(out, arg, ((index - ARG_REGS.len()) as i32) * 4);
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
                load_operand_into(frame, allocation, out, value, Reg::A0)?;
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

fn has_phi_copies(copies: &PhiCopies, pred: &str, succ: &str) -> bool {
    copies
        .get(&(pred.to_string(), succ.to_string()))
        .is_some_and(|copies| !copies.is_empty())
}

fn emit_phi_copies(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    copies: &PhiCopies,
    pred: &str,
    succ: &str,
) -> Result<(), BackendError> {
    let Some(edge_copies) = copies.get(&(pred.to_string(), succ.to_string())) else {
        return Ok(());
    };
    for (dst, src) in edge_copies {
        let preferred_dst = match allocation.location(*dst)? {
            RegLocation::Phys(reg) => Some(reg),
            RegLocation::Spill => None,
        };
        let src = load_operand(frame, allocation, out, src, preferred_dst)?;
        write_phys_to_vreg(frame, allocation, out, src, *dst)?;
    }
    Ok(())
}

fn emit_binary_inst(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    op: BinaryOp,
    dst: VirtualReg,
    lhs: &Operand,
    rhs: &Operand,
) -> Result<(), BackendError> {
    let lhs_source = operand_phys_source(allocation, lhs)?;
    let rhs_source = operand_phys_source(allocation, rhs)?;
    let dst_reg = match allocation.location(dst)? {
        RegLocation::Phys(reg) => reg,
        RegLocation::Spill => ScratchRegs::none().choose(&blocked_regs([lhs_source, rhs_source])),
    };

    let lhs_reg = match lhs_source {
        Some(reg) => reg,
        None if rhs_source != Some(dst_reg) => dst_reg,
        None => ScratchRegs::none().choose(&blocked_regs([Some(dst_reg), rhs_source])),
    };

    let rhs_reg = match rhs_source {
        Some(reg) => reg,
        None if lhs_reg != dst_reg => dst_reg,
        None => {
            ScratchRegs::none().choose(&blocked_regs([Some(dst_reg), Some(lhs_reg), lhs_source]))
        }
    };

    load_operand_into(frame, allocation, out, lhs, lhs_reg)?;
    load_operand_into(frame, allocation, out, rhs, rhs_reg)?;

    emit_binary(op, out, dst_reg, lhs_reg, rhs_reg);
    write_phys_to_vreg(frame, allocation, out, dst_reg, dst)
}

fn blocked_regs(regs: impl IntoIterator<Item = Option<Reg>>) -> Vec<Reg> {
    regs.into_iter().flatten().collect()
}

fn operand_phys_source(
    allocation: &FunctionAllocation,
    operand: &Operand,
) -> Result<Option<Reg>, BackendError> {
    let Operand::Reg(reg) = operand else {
        return Ok(None);
    };
    match allocation.location(*reg)? {
        RegLocation::Phys(reg) => Ok(Some(reg)),
        RegLocation::Spill => Ok(None),
    }
}

fn emit_binary(op: BinaryOp, out: &mut Vec<AsmInst>, dst: Reg, lhs: Reg, rhs: Reg) {
    match op {
        BinaryOp::Add => out.push(AsmInst::Add {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Sub => out.push(AsmInst::Sub {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Mul => out.push(AsmInst::Mul {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Div => out.push(AsmInst::Div {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Mod => out.push(AsmInst::Rem {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::And => out.push(AsmInst::And {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Or => out.push(AsmInst::Or {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Xor => out.push(AsmInst::Xor {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Shl => out.push(AsmInst::Sll {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Shr => out.push(AsmInst::Srl {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Sar => out.push(AsmInst::Sra {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Lt => out.push(AsmInst::Slt {
            rd: dst,
            rs1: lhs,
            rs2: rhs,
        }),
        BinaryOp::Gt => out.push(AsmInst::Slt {
            rd: dst,
            rs1: rhs,
            rs2: lhs,
        }),
        BinaryOp::Eq => {
            out.push(AsmInst::Xor {
                rd: dst,
                rs1: lhs,
                rs2: rhs,
            });
            out.push(AsmInst::Seqz { rd: dst, rs: dst });
        }
        BinaryOp::NotEq => {
            out.push(AsmInst::Xor {
                rd: dst,
                rs1: lhs,
                rs2: rhs,
            });
            out.push(AsmInst::Snez { rd: dst, rs: dst });
        }
        BinaryOp::Le => {
            out.push(AsmInst::Slt {
                rd: dst,
                rs1: rhs,
                rs2: lhs,
            });
            out.push(AsmInst::Xori {
                rd: dst,
                rs: dst,
                imm: 1,
            });
        }
        BinaryOp::Ge => {
            out.push(AsmInst::Slt {
                rd: dst,
                rs1: lhs,
                rs2: rhs,
            });
            out.push(AsmInst::Xori {
                rd: dst,
                rs: dst,
                imm: 1,
            });
        }
    }
}

fn load_operand_into(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    dst: Reg,
) -> Result<Reg, BackendError> {
    match operand {
        Operand::Reg(reg) => {
            read_vreg_to_phys(frame, allocation, out, *reg, dst)?;
            Ok(dst)
        }
        Operand::Imm(value) => {
            out.push(AsmInst::Li {
                rd: dst,
                imm: *value,
            });
            Ok(dst)
        }
    }
}

fn load_operand(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    preferred: Option<Reg>,
) -> Result<Reg, BackendError> {
    match operand {
        Operand::Reg(reg) => match allocation.location(*reg)? {
            RegLocation::Phys(src) => Ok(src),
            RegLocation::Spill => {
                let dst = preferred.unwrap_or(Reg::T0);
                load_operand_into(frame, allocation, out, operand, dst)
            }
        },
        Operand::Imm(_) => {
            let dst = preferred.unwrap_or(Reg::T0);
            load_operand_into(frame, allocation, out, operand, dst)
        }
    }
}

fn vreg_write_dst(allocation: &FunctionAllocation, reg: VirtualReg) -> Result<Reg, BackendError> {
    match allocation.location(reg)? {
        RegLocation::Phys(reg) => Ok(reg),
        RegLocation::Spill => Ok(Reg::T0),
    }
}

fn load_object_addr(
    frame: &FrameInfo,
    out: &mut Vec<AsmInst>,
    object: &Object,
    dst: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .object_slots
        .get(object)
        .copied()
        .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
    emit_add_imm(out, dst, Reg::Sp, slot.offset);
    Ok(())
}

fn load_source_value(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    src: &LoadSource,
    dst: Reg,
) -> Result<(), BackendError> {
    match src {
        LoadSource::Imm(value) => {
            out.push(AsmInst::Li {
                rd: dst,
                imm: *value,
            });
            Ok(())
        }
        LoadSource::Address(address) => load_address_value(frame, allocation, out, address, dst),
        LoadSource::Label(label) => {
            out.push(AsmInst::La {
                rd: dst,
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
    dst: Reg,
) -> Result<(), BackendError> {
    let slot = frame
        .object_slots
        .get(object)
        .copied()
        .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
    emit_load_stack(out, dst, slot.offset);
    Ok(())
}

fn load_address_value(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    address: &Address,
    dst: Reg,
) -> Result<(), BackendError> {
    match address {
        Address::Mem(mem) => load_mem_value(frame, allocation, out, mem, dst),
        Address::Object(object) => load_object_value(frame, out, object, dst),
        Address::Global(label) => {
            out.push(AsmInst::La {
                rd: dst,
                label: label.clone(),
            });
            out.push(AsmInst::Lw {
                rd: dst,
                offset: 0,
                base: dst,
            });
            Ok(())
        }
    }
}

fn load_mem_value(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    dst: Reg,
) -> Result<(), BackendError> {
    if let RegLocation::Phys(base) = allocation.location(mem.base)?
        && fits_i12(mem.offset)
    {
        out.push(AsmInst::Lw {
            rd: dst,
            offset: mem.offset,
            base,
        });
    } else {
        load_mem_addr(frame, allocation, out, mem, dst)?;
        out.push(AsmInst::Lw {
            rd: dst,
            offset: 0,
            base: dst,
        });
    }
    Ok(())
}

fn load_mem_addr(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    dst: Reg,
) -> Result<(), BackendError> {
    load_mem_addr_with_scratch(frame, allocation, out, mem, dst, ScratchRegs::none())
}

fn load_mem_addr_with_scratch(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    dst: Reg,
    scratch: ScratchRegs<'_>,
) -> Result<(), BackendError> {
    read_vreg_to_phys_with_scratch(frame, allocation, out, mem.base, dst, scratch)?;
    if mem.offset != 0 {
        emit_add_imm_with_scratch(out, dst, dst, mem.offset, scratch);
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
            if let RegLocation::Phys(base) = allocation.location(mem.base)?
                && fits_i12(mem.offset)
            {
                out.push(AsmInst::Sw {
                    rs: src,
                    offset: mem.offset,
                    base,
                });
                return Ok(());
            }
            let preserved = [src];
            let scratch = ScratchRegs::preserving(&preserved);
            let addr = scratch.choose(&[]);
            load_mem_addr_with_scratch(frame, allocation, out, mem, addr, scratch)?;
            out.push(AsmInst::Sw {
                rs: src,
                offset: 0,
                base: addr,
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
            let preserved = [src];
            let scratch = ScratchRegs::preserving(&preserved);
            let addr = scratch.choose(&[]);
            out.push(AsmInst::La {
                rd: addr,
                label: label.clone(),
            });
            out.push(AsmInst::Sw {
                rs: src,
                offset: 0,
                base: addr,
            });
            Ok(())
        }
    }
}

fn read_vreg_to_phys(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    vreg: VirtualReg,
    reg: Reg,
) -> Result<(), BackendError> {
    read_vreg_to_phys_with_scratch(frame, allocation, out, vreg, reg, ScratchRegs::none())
}

fn read_vreg_to_phys_with_scratch(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    vreg: VirtualReg,
    reg: Reg,
    scratch: ScratchRegs<'_>,
) -> Result<(), BackendError> {
    match allocation.location(vreg)? {
        RegLocation::Phys(src) => {
            if src != reg {
                out.push(AsmInst::Mv { rd: reg, rs: src });
            }
            Ok(())
        }
        RegLocation::Spill => {
            let slot = frame.reg_slots.get(&vreg).copied().ok_or_else(|| {
                BackendError::lowering(format!("missing spill slot for `{vreg}`"))
            })?;
            emit_load_stack_with_scratch(out, reg, slot.offset, scratch);
            Ok(())
        }
    }
}

fn write_phys_to_vreg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    reg: Reg,
    vreg: VirtualReg,
) -> Result<(), BackendError> {
    match allocation.location(vreg)? {
        RegLocation::Phys(dst) => {
            if dst != reg {
                out.push(AsmInst::Mv { rd: dst, rs: reg });
            }
            Ok(())
        }
        RegLocation::Spill => {
            let slot = frame.reg_slots.get(&vreg).copied().ok_or_else(|| {
                BackendError::lowering(format!("missing spill slot for `{vreg}`"))
            })?;
            emit_store_stack(out, reg, slot.offset);
            Ok(())
        }
    }
}

fn emit_add_imm(out: &mut Vec<AsmInst>, rd: Reg, rs: Reg, imm: i32) {
    emit_add_imm_with_scratch(out, rd, rs, imm, ScratchRegs::none());
}

fn emit_add_imm_with_scratch(
    out: &mut Vec<AsmInst>,
    rd: Reg,
    rs: Reg,
    imm: i32,
    scratch: ScratchRegs<'_>,
) {
    if fits_i12(imm) {
        out.push(AsmInst::Addi { rd, rs, imm });
    } else {
        let addr = scratch.choose(&[rd, rs]);
        out.push(AsmInst::Li { rd: addr, imm });
        out.push(AsmInst::Add {
            rd,
            rs1: rs,
            rs2: addr,
        });
    }
}

fn emit_load_stack(out: &mut Vec<AsmInst>, rd: Reg, offset: i32) {
    emit_load_stack_with_scratch(out, rd, offset, ScratchRegs::none());
}

fn emit_load_stack_with_scratch(
    out: &mut Vec<AsmInst>,
    rd: Reg,
    offset: i32,
    scratch: ScratchRegs<'_>,
) {
    if fits_i12(offset) {
        out.push(AsmInst::Lw {
            rd,
            offset,
            base: Reg::Sp,
        });
    } else {
        let addr = scratch.choose(&[rd]);
        emit_add_imm_with_scratch(out, addr, Reg::Sp, offset, scratch);
        out.push(AsmInst::Lw {
            rd,
            offset: 0,
            base: addr,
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
        let preserved = [rs];
        let scratch = ScratchRegs::preserving(&preserved);
        let addr = scratch.choose(&[]);
        emit_add_imm_with_scratch(out, addr, Reg::Sp, offset, scratch);
        out.push(AsmInst::Sw {
            rs,
            offset: 0,
            base: addr,
        });
    }
}

#[derive(Clone, Copy)]
struct ScratchRegs<'a> {
    preserved: &'a [Reg],
}

impl ScratchRegs<'_> {
    fn none() -> Self {
        Self { preserved: &[] }
    }

    fn preserving(preserved: &[Reg]) -> ScratchRegs<'_> {
        ScratchRegs { preserved }
    }

    fn choose(self, blocked: &[Reg]) -> Reg {
        [Reg::T0, Reg::T1, Reg::T2]
            .into_iter()
            .find(|reg| !blocked.contains(reg) && !self.preserved.contains(reg))
            .expect("at least one temporary register must be available")
    }
}

fn fits_i12(value: i32) -> bool {
    (-2048..=2047).contains(&value)
}
