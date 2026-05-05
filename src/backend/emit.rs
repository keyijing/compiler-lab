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
            let target = vreg_write_target(allocation, param, &[])?;
            emit_load_stack(
                &mut prologue,
                target,
                frame.size + ((index - ARG_REGS.len()) as i32) * 4,
            );
            write_phys_to_vreg(&frame, allocation, &mut prologue, target, param)?;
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
        Inst::Load { dst, src } => emit_load_to_vreg(frame, allocation, out, src, *dst),
        Inst::AddrOf { dst, src } => emit_addr_of_to_vreg(frame, allocation, out, src, *dst),
        Inst::Store { dst, src } => emit_store_inst(frame, allocation, out, dst, src),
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
            let cond = load_operand_for_use(frame, allocation, out, cond, &[], None)?;
            out.push(AsmInst::Bnez {
                rs: cond.reg,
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
                let excluded = operands_phys_regs(allocation, &args[index + 1..])?;
                load_operand_to_fixed_reg(frame, allocation, out, arg, ARG_REGS[index], &excluded)?;
            }
            for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                let excluded = operands_phys_regs(allocation, &args[index + 1..])?;
                let arg = load_operand_for_use(frame, allocation, out, arg, &excluded, None)?;
                emit_store_stack_excluding(
                    out,
                    arg.reg,
                    ((index - ARG_REGS.len()) as i32) * 4,
                    &excluded,
                );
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
        copy_operand_to_vreg(frame, allocation, out, src, *dst)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct OperandReg {
    reg: Reg,
    owned: bool,
}

fn emit_load_to_vreg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    src: &LoadSource,
    dst: VirtualReg,
) -> Result<(), BackendError> {
    let excluded = load_source_phys_regs(allocation, src)?;
    let target = vreg_write_target(allocation, dst, &excluded)?;
    load_source_value(frame, allocation, out, src, target)?;
    write_phys_to_vreg(frame, allocation, out, target, dst)
}

fn emit_addr_of_to_vreg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    src: &Object,
    dst: VirtualReg,
) -> Result<(), BackendError> {
    let target = vreg_write_target(allocation, dst, &[])?;
    load_object_addr(frame, out, src, target)?;
    write_phys_to_vreg(frame, allocation, out, target, dst)
}

fn emit_store_inst(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    dst: &StoreDest,
    src: &Operand,
) -> Result<(), BackendError> {
    let excluded = address_phys_regs(allocation, dst)?;
    let src = load_operand_for_use(frame, allocation, out, src, &excluded, None)?;
    store_to_dest(frame, allocation, out, dst, src.reg)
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
    let source_regs = operand_phys_regs(allocation, lhs, rhs)?;
    let dst_reg = match allocation.location(dst)? {
        RegLocation::Phys(reg) => Some(reg),
        RegLocation::Spill => None,
    };

    let lhs_preferred = dst_reg.filter(|reg| !source_regs.contains(reg));
    let lhs = load_operand_for_use(frame, allocation, out, lhs, &source_regs, lhs_preferred)?;

    let mut rhs_excluded = source_regs.clone();
    rhs_excluded.push(lhs.reg);
    let rhs_preferred = dst_reg.filter(|reg| !rhs_excluded.contains(reg));
    let rhs = load_operand_for_use(frame, allocation, out, rhs, &rhs_excluded, rhs_preferred)?;

    let result = dst_reg.unwrap_or_else(|| {
        if lhs.owned {
            lhs.reg
        } else if rhs.owned {
            rhs.reg
        } else {
            choose_scratch(&source_regs)
        }
    });
    emit_binary(op, out, result, lhs.reg, rhs.reg);
    write_phys_to_vreg(frame, allocation, out, result, dst)
}

fn copy_operand_to_vreg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    src: &Operand,
    dst: VirtualReg,
) -> Result<(), BackendError> {
    let source = operand_phys_reg(allocation, src)?;
    let excluded = source.into_iter().collect::<Vec<_>>();
    let preferred = match allocation.location(dst)? {
        RegLocation::Phys(reg) if !excluded.contains(&reg) => Some(reg),
        RegLocation::Phys(_) | RegLocation::Spill => None,
    };
    let src = load_operand_for_use(frame, allocation, out, src, &excluded, preferred)?;
    write_phys_to_vreg(frame, allocation, out, src.reg, dst)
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

fn load_operand(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    target: Reg,
) -> Result<(), BackendError> {
    load_operand_to_fixed_reg(frame, allocation, out, operand, target, &[])
}

fn load_operand_to_fixed_reg(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    target: Reg,
    excluded: &[Reg],
) -> Result<(), BackendError> {
    match operand {
        Operand::Reg(reg) => {
            read_vreg_to_phys_excluding(frame, allocation, out, *reg, target, excluded)
        }
        Operand::Imm(value) => {
            out.push(AsmInst::Li {
                rd: target,
                imm: *value,
            });
            Ok(())
        }
    }
}

fn load_operand_for_use(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    operand: &Operand,
    excluded: &[Reg],
    preferred: Option<Reg>,
) -> Result<OperandReg, BackendError> {
    match operand {
        Operand::Reg(reg) => match allocation.location(*reg)? {
            RegLocation::Phys(source) => Ok(OperandReg {
                reg: source,
                owned: false,
            }),
            RegLocation::Spill => {
                let target = materialization_target(excluded, preferred);
                read_vreg_to_phys_excluding(frame, allocation, out, *reg, target, excluded)?;
                Ok(OperandReg {
                    reg: target,
                    owned: true,
                })
            }
        },
        Operand::Imm(value) => {
            let target = materialization_target(excluded, preferred);
            out.push(AsmInst::Li {
                rd: target,
                imm: *value,
            });
            Ok(OperandReg {
                reg: target,
                owned: true,
            })
        }
    }
}

fn materialization_target(excluded: &[Reg], preferred: Option<Reg>) -> Reg {
    preferred
        .filter(|reg| !excluded.contains(reg))
        .unwrap_or_else(|| choose_scratch(excluded))
}

fn vreg_write_target(
    allocation: &FunctionAllocation,
    reg: VirtualReg,
    excluded: &[Reg],
) -> Result<Reg, BackendError> {
    match allocation.location(reg)? {
        RegLocation::Phys(reg) => Ok(reg),
        RegLocation::Spill => Ok(choose_scratch(excluded)),
    }
}

fn operand_phys_regs(
    allocation: &FunctionAllocation,
    lhs: &Operand,
    rhs: &Operand,
) -> Result<Vec<Reg>, BackendError> {
    let mut regs = Vec::new();
    if let Some(reg) = operand_phys_reg(allocation, lhs)? {
        regs.push(reg);
    }
    if let Some(reg) = operand_phys_reg(allocation, rhs)? {
        regs.push(reg);
    }
    Ok(regs)
}

fn operands_phys_regs(
    allocation: &FunctionAllocation,
    operands: &[Operand],
) -> Result<Vec<Reg>, BackendError> {
    let mut regs = Vec::new();
    for operand in operands {
        if let Some(reg) = operand_phys_reg(allocation, operand)? {
            regs.push(reg);
        }
    }
    Ok(regs)
}

fn operand_phys_reg(
    allocation: &FunctionAllocation,
    operand: &Operand,
) -> Result<Option<Reg>, BackendError> {
    match operand {
        Operand::Reg(reg) => match allocation.location(*reg)? {
            RegLocation::Phys(reg) => Ok(Some(reg)),
            RegLocation::Spill => Ok(None),
        },
        Operand::Imm(_) => Ok(None),
    }
}

fn load_source_phys_regs(
    allocation: &FunctionAllocation,
    source: &LoadSource,
) -> Result<Vec<Reg>, BackendError> {
    match source {
        LoadSource::Address(address) => address_phys_regs(allocation, address),
        LoadSource::Imm(_) | LoadSource::Label(_) => Ok(Vec::new()),
    }
}

fn address_phys_regs(
    allocation: &FunctionAllocation,
    address: &Address,
) -> Result<Vec<Reg>, BackendError> {
    match address {
        Address::Mem(mem) => match allocation.location(mem.base)? {
            RegLocation::Phys(reg) => Ok(vec![reg]),
            RegLocation::Spill => Ok(Vec::new()),
        },
        Address::Object(_) | Address::Global(_) => Ok(Vec::new()),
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
        Address::Mem(mem) => load_mem_value(frame, allocation, out, mem, target),
        Address::Object(object) => load_object_value(frame, out, object, target),
        Address::Global(label) => {
            out.push(AsmInst::La {
                rd: target,
                label: label.clone(),
            });
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: target,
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
    target: Reg,
) -> Result<(), BackendError> {
    match allocation.location(mem.base)? {
        RegLocation::Phys(base) if fits_i12(mem.offset) => {
            out.push(AsmInst::Lw {
                rd: target,
                offset: mem.offset,
                base,
            });
            Ok(())
        }
        RegLocation::Phys(base) => {
            emit_add_imm(out, target, base, mem.offset);
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: target,
            });
            Ok(())
        }
        RegLocation::Spill => {
            read_vreg_to_phys(frame, allocation, out, mem.base, target)?;
            if mem.offset != 0 {
                emit_add_imm(out, target, target, mem.offset);
            }
            out.push(AsmInst::Lw {
                rd: target,
                offset: 0,
                base: target,
            });
            Ok(())
        }
    }
}

fn load_mem_addr_excluding(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    mem: &Mem,
    target: Reg,
    excluded: &[Reg],
) -> Result<(), BackendError> {
    read_vreg_to_phys_excluding(frame, allocation, out, mem.base, target, excluded)?;
    if mem.offset != 0 {
        emit_add_imm_excluding(out, target, target, mem.offset, excluded);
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
            let mut excluded = vec![src];
            excluded.extend(address_phys_regs(allocation, dst)?);
            let addr = choose_scratch(&excluded);
            load_mem_addr_excluding(frame, allocation, out, mem, addr, &[src])?;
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
            let addr = choose_scratch(&[src]);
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
    reg: VirtualReg,
    target: Reg,
) -> Result<(), BackendError> {
    read_vreg_to_phys_excluding(frame, allocation, out, reg, target, &[])
}

fn read_vreg_to_phys_excluding(
    frame: &FrameInfo,
    allocation: &FunctionAllocation,
    out: &mut Vec<AsmInst>,
    reg: VirtualReg,
    target: Reg,
    excluded: &[Reg],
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
            emit_load_stack_excluding(out, target, slot.offset, excluded);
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
    emit_add_imm_excluding(out, rd, rs, imm, &[]);
}

fn emit_add_imm_excluding(out: &mut Vec<AsmInst>, rd: Reg, rs: Reg, imm: i32, excluded: &[Reg]) {
    if fits_i12(imm) {
        out.push(AsmInst::Addi { rd, rs, imm });
    } else {
        let excluded = scratch_exclusions(excluded, &[rd, rs]);
        let scratch = choose_scratch(&excluded);
        out.push(AsmInst::Li { rd: scratch, imm });
        out.push(AsmInst::Add {
            rd,
            rs1: rs,
            rs2: scratch,
        });
    }
}

fn emit_load_stack(out: &mut Vec<AsmInst>, rd: Reg, offset: i32) {
    emit_load_stack_excluding(out, rd, offset, &[]);
}

fn emit_load_stack_excluding(out: &mut Vec<AsmInst>, rd: Reg, offset: i32, excluded: &[Reg]) {
    if fits_i12(offset) {
        out.push(AsmInst::Lw {
            rd,
            offset,
            base: Reg::Sp,
        });
    } else {
        let excluded = scratch_exclusions(excluded, &[rd]);
        let scratch = choose_scratch(&excluded);
        emit_add_imm_excluding(out, scratch, Reg::Sp, offset, &excluded);
        out.push(AsmInst::Lw {
            rd,
            offset: 0,
            base: scratch,
        });
    }
}

fn emit_store_stack(out: &mut Vec<AsmInst>, rs: Reg, offset: i32) {
    emit_store_stack_excluding(out, rs, offset, &[]);
}

fn emit_store_stack_excluding(out: &mut Vec<AsmInst>, rs: Reg, offset: i32, excluded: &[Reg]) {
    if fits_i12(offset) {
        out.push(AsmInst::Sw {
            rs,
            offset,
            base: Reg::Sp,
        });
    } else {
        let excluded = scratch_exclusions(excluded, &[rs]);
        let scratch = choose_scratch(&excluded);
        emit_add_imm_excluding(out, scratch, Reg::Sp, offset, &excluded);
        out.push(AsmInst::Sw {
            rs,
            offset: 0,
            base: scratch,
        });
    }
}

fn scratch_exclusions(excluded: &[Reg], extra: &[Reg]) -> Vec<Reg> {
    excluded.iter().chain(extra).copied().collect()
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
