use std::collections::HashMap;

use crate::backend::asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg};
use crate::backend::error::BackendError;
use crate::backend::frame::{FrameInfo, layout_frame};
use crate::backend::regalloc::{
    AllocatedProgram, FunctionAllocation, RegLocation, RematerializedValue,
    collect_rematerialized_values,
};
use crate::ir::{
    Address, BinaryOp, Block, BranchCond, CompareOp, Data, Function, Global, Inst, LoadSource,
    Operand, Program, Section, Terminator, VirtualReg,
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

const BRANCH_RANGE_BYTES: i32 = 4096;
const JUMP_RANGE_BYTES: i32 = 1_048_576;
const MAX_CSD_MUL_TERMS: usize = 2;

type PhiCopies = HashMap<(String, String), Vec<(VirtualReg, Operand)>>;

#[derive(Clone, Debug)]
enum PhiCopySrc {
    Operand(Operand),
    Temp(Reg),
}

#[derive(Clone, Debug)]
struct PhiCopy {
    dst: VirtualReg,
    src: PhiCopySrc,
}

pub fn emit_asm_program(
    program: &Program,
    allocations: &AllocatedProgram,
) -> Result<AsmProgram, BackendError> {
    Ok(AsmProgram {
        globals: program.globals.iter().map(emit_global).collect(),
        functions: program
            .functions
            .iter()
            .map(|function| emit_function(function, allocations))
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
    allocations: &AllocatedProgram,
) -> Result<AsmFunction, BackendError> {
    let allocation = allocations.functions.get(&function.label).ok_or_else(|| {
        BackendError::lowering(format!(
            "missing register allocation for function `{}`",
            function.label
        ))
    })?;
    let mut phi_copies = PhiCopies::new();
    for block in &function.blocks {
        for inst in &block.insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };
            for (pred, value) in incoming {
                phi_copies
                    .entry((pred.clone(), block.label.clone()))
                    .or_default()
                    .push((*dst, value.clone()));
            }
        }
    }

    FunctionEmitter {
        function,
        allocation,
        frame: layout_frame(function, allocation)?,
        rematerialized: collect_rematerialized_values(function),
        phi_copies,
        exit_label: format!(".L{}_exit", function.label),
        zero_memory_counter: 0,
    }
    .emit()
}

struct FunctionEmitter<'a> {
    function: &'a Function,
    allocation: &'a FunctionAllocation,
    frame: FrameInfo,
    rematerialized: HashMap<VirtualReg, RematerializedValue>,
    phi_copies: PhiCopies,
    exit_label: String,
    zero_memory_counter: usize,
}

impl FunctionEmitter<'_> {
    fn emit(mut self) -> Result<AsmFunction, BackendError> {
        let prologue = self.emit_prologue()?;
        let mut blocks = Vec::new();
        for block in &self.function.blocks {
            blocks.push(self.emit_block(block)?);
        }
        let epilogue = self.emit_epilogue()?;
        let body = layout_function_body(
            &self.function.label,
            blocks,
            self.exit_label.clone(),
            epilogue,
        )?;

        Ok(AsmFunction {
            label: self.function.label.clone(),
            prologue,
            body,
        })
    }

    fn emit_prologue(&self) -> Result<Vec<AsmInst>, BackendError> {
        let mut prologue = Vec::new();
        if self.frame.size != 0 {
            emit_add_imm(&mut prologue, Reg::Sp, Reg::Sp, -self.frame.size);
        }
        if let Some(slot) = self.frame.ra_slot {
            self.store_stack(&mut prologue, Reg::Ra, slot.offset, &[])?;
        }
        for reg in &self.allocation.used_callee_saved {
            let slot = self
                .frame
                .saved_reg_slots
                .get(reg)
                .copied()
                .ok_or_else(|| BackendError::lowering("missing saved-register stack slot"))?;
            self.store_stack(&mut prologue, *reg, slot.offset, &[])?;
        }
        for (index, param) in self.function.params.iter().copied().enumerate() {
            if index < ARG_REGS.len() {
                self.store_vreg(&mut prologue, ARG_REGS[index], param, &[])?;
            } else {
                let dst = self.select_reg_for_vreg(param)?;
                self.load_stack(
                    &mut prologue,
                    dst,
                    self.frame.size + ((index - ARG_REGS.len()) as i32) * 4,
                    &[],
                )?;
                self.store_vreg(&mut prologue, dst, param, &[])?;
            }
        }
        Ok(prologue)
    }

    fn emit_epilogue(&self) -> Result<Vec<AsmInst>, BackendError> {
        let mut epilogue = Vec::new();
        for reg in self.allocation.used_callee_saved.iter().rev() {
            let slot = self
                .frame
                .saved_reg_slots
                .get(reg)
                .copied()
                .ok_or_else(|| BackendError::lowering("missing saved-register stack slot"))?;
            self.load_stack(&mut epilogue, *reg, slot.offset, &[])?;
        }
        if let Some(slot) = self.frame.ra_slot {
            self.load_stack(&mut epilogue, Reg::Ra, slot.offset, &[])?;
        }
        if self.frame.size != 0 {
            emit_add_imm(&mut epilogue, Reg::Sp, Reg::Sp, self.frame.size);
        }
        epilogue.push(AsmInst::Ret);
        Ok(epilogue)
    }

    fn emit_block(&mut self, block: &Block) -> Result<AsmBlock, BackendError> {
        let mut insts = Vec::new();
        for inst in &block.insts {
            self.emit_inst(&block.label, inst, &mut insts)?;
        }
        if let Some(terminator) = &block.terminator {
            self.emit_terminator(&block.label, terminator, &mut insts)?;
        }
        Ok(AsmBlock {
            label: block.label.clone(),
            insts,
        })
    }

    fn emit_inst(
        &mut self,
        block_label: &str,
        inst: &Inst,
        out: &mut Vec<AsmInst>,
    ) -> Result<(), BackendError> {
        match inst {
            Inst::Phi { .. } => Ok(()),
            Inst::Move { dst, src } => {
                let dst_reg = self.select_reg_for_vreg(*dst)?;
                let src_reg = self.load_operand(out, &Operand::Reg(*src), Some(dst_reg), &[])?;
                self.store_vreg(out, src_reg, *dst, &[])
            }
            Inst::Load { dst, src } => {
                if self.spilled_rematerialized_value(*dst)?.is_some() {
                    return Ok(());
                }
                let dst_reg = self.select_reg_for_vreg(*dst)?;
                match src {
                    LoadSource::Imm(value) => out.push(AsmInst::Li {
                        rd: dst_reg,
                        imm: *value,
                    }),
                    LoadSource::Address(address) => {
                        let addr = self.lower_address(out, address, &[])?;
                        out.push(AsmInst::Lw {
                            rd: dst_reg,
                            offset: addr.imm,
                            base: addr.base,
                        });
                    }
                    LoadSource::Label(label) => out.push(AsmInst::La {
                        rd: dst_reg,
                        label: label.clone(),
                    }),
                }
                self.store_vreg(out, dst_reg, *dst, &[])
            }
            Inst::AddrOf { dst, src } => {
                if self.spilled_rematerialized_value(*dst)?.is_some() {
                    return Ok(());
                }
                let dst_reg = self.select_reg_for_vreg(*dst)?;
                let slot = self
                    .frame
                    .object_slots
                    .get(src)
                    .copied()
                    .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
                emit_add_imm(out, dst_reg, Reg::Sp, slot.offset);
                self.store_vreg(out, dst_reg, *dst, &[])
            }
            Inst::Store { dst, src } => {
                let src_reg = self.load_operand(out, src, None, &[])?;
                let preserved = [src_reg];
                let addr = self.lower_address(out, dst, &preserved)?;
                out.push(AsmInst::Sw {
                    rs: src_reg,
                    offset: addr.imm,
                    base: addr.base,
                });
                Ok(())
            }
            Inst::Zero { dst, size } => self.emit_zero_memory(out, block_label, dst, *size),
            Inst::Binary { op, dst, lhs, rhs } => self.emit_binary_inst(out, *op, *dst, lhs, rhs),
            Inst::Call { dst, callee, args } => {
                for (index, arg) in args.iter().enumerate().take(ARG_REGS.len()) {
                    self.load_operand(out, arg, Some(ARG_REGS[index]), &[])?;
                }
                for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                    let arg_reg = self.load_operand(out, arg, None, &[])?;
                    self.store_stack(out, arg_reg, ((index - ARG_REGS.len()) as i32) * 4, &[])?;
                }
                out.push(AsmInst::Call {
                    label: callee.clone(),
                });
                if let Some(dst) = dst {
                    self.store_vreg(out, Reg::A0, *dst, &[])?;
                }
                Ok(())
            }
        }
    }

    fn emit_terminator(
        &mut self,
        block_label: &str,
        terminator: &Terminator,
        out: &mut Vec<AsmInst>,
    ) -> Result<(), BackendError> {
        match terminator {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                if self
                    .phi_copies
                    .get(&(block_label.to_string(), then_bb.clone()))
                    .is_some_and(|copies| !copies.is_empty())
                    || self
                        .phi_copies
                        .get(&(block_label.to_string(), else_bb.clone()))
                        .is_some_and(|copies| !copies.is_empty())
                {
                    return Err(BackendError::lowering(
                        "phi copies on conditional edges require edge splitting",
                    ));
                }
                self.emit_branch_cond(out, cond, then_bb)?;
                out.push(AsmInst::J {
                    label: else_bb.clone(),
                });
                Ok(())
            }
            Terminator::Jump { target: jump_dst } => {
                self.emit_phi_copies(out, block_label, jump_dst)?;
                out.push(AsmInst::J {
                    label: jump_dst.clone(),
                });
                Ok(())
            }
            Terminator::Ret { value } => {
                if let Some(value) = value.as_ref() {
                    self.load_operand(out, value, Some(Reg::A0), &[])?;
                }
                out.push(AsmInst::J {
                    label: self.exit_label.clone(),
                });
                Ok(())
            }
        }
    }

    fn emit_branch_cond(
        &self,
        out: &mut Vec<AsmInst>,
        cond: &BranchCond,
        then_bb: &str,
    ) -> Result<(), BackendError> {
        match cond {
            BranchCond::Truthy(cond) => {
                let cond_reg = self.load_operand(out, cond, None, &[])?;
                out.push(AsmInst::Bnez {
                    rs: cond_reg,
                    label: then_bb.to_string(),
                });
            }
            BranchCond::Compare { op, lhs, rhs } => {
                let lhs_reg = self.load_binary_operand(out, lhs, &[])?;
                let rhs_reg = self.load_binary_operand(out, rhs, &[lhs_reg])?;
                emit_compare_branch(out, *op, lhs_reg, rhs_reg, then_bb.to_string());
            }
        }
        Ok(())
    }

    fn emit_phi_copies(
        &self,
        out: &mut Vec<AsmInst>,
        pred: &str,
        succ: &str,
    ) -> Result<(), BackendError> {
        let Some(edge_copies) = self.phi_copies.get(&(pred.to_string(), succ.to_string())) else {
            return Ok(());
        };
        let mut pending = Vec::new();
        for (dst, src) in edge_copies {
            let is_self = match src {
                Operand::Reg(src) => {
                    match (
                        self.allocation.location(*dst)?,
                        self.allocation.location(*src)?,
                    ) {
                        (RegLocation::Phys(dst), RegLocation::Phys(src)) => dst == src,
                        (RegLocation::Spill, RegLocation::Spill) => dst == src,
                        _ => false,
                    }
                }
                Operand::Imm(_) => false,
            };
            if is_self {
                continue;
            }
            pending.push(PhiCopy {
                dst: *dst,
                src: PhiCopySrc::Operand(src.clone()),
            });
        }

        while !pending.is_empty() {
            let mut ready = None;
            for (index, copy) in pending.iter().enumerate() {
                let RegLocation::Phys(dst) = self.allocation.location(copy.dst)? else {
                    ready = Some(index);
                    break;
                };
                if !pending.iter().try_fold(false, |used, pending_copy| {
                    if used {
                        Ok(true)
                    } else {
                        self.phi_copy_source_reg(&pending_copy.src)
                            .map(|src| src == Some(dst))
                    }
                })? {
                    ready = Some(index);
                    break;
                }
            }
            if let Some(index) = ready {
                let copy = pending.remove(index);
                let preserved = phi_copy_temps(&pending);
                self.emit_phi_copy(out, copy, &preserved)?;
                continue;
            }

            let mut cycle_src = None;
            for (index, copy) in pending.iter().enumerate() {
                if let Some(src) = self.phi_copy_source_reg(&copy.src)? {
                    cycle_src = Some((index, src));
                    break;
                }
            }
            let (index, src) = cycle_src
                .ok_or_else(|| BackendError::lowering("could not resolve phi copy cycle"))?;
            let temp = choose_scratch(&phi_copy_temps(&pending));
            out.push(AsmInst::Mv { rd: temp, rs: src });
            pending[index].src = PhiCopySrc::Temp(temp);
        }
        Ok(())
    }

    fn emit_phi_copy(
        &self,
        out: &mut Vec<AsmInst>,
        copy: PhiCopy,
        preserved: &[Reg],
    ) -> Result<(), BackendError> {
        let src = match copy.src {
            PhiCopySrc::Operand(operand) => {
                let preferred_dst = match self.allocation.location(copy.dst)? {
                    RegLocation::Phys(reg) => Some(reg),
                    RegLocation::Spill => None,
                };
                self.load_operand(out, &operand, preferred_dst, preserved)?
            }
            PhiCopySrc::Temp(reg) => reg,
        };
        self.store_vreg(out, src, copy.dst, preserved)
    }

    fn phi_copy_source_reg(&self, src: &PhiCopySrc) -> Result<Option<Reg>, BackendError> {
        match src {
            PhiCopySrc::Operand(Operand::Reg(reg)) => match self.allocation.location(*reg)? {
                RegLocation::Phys(reg) => Ok(Some(reg)),
                RegLocation::Spill => Ok(None),
            },
            PhiCopySrc::Operand(Operand::Imm(_)) | PhiCopySrc::Temp(_) => Ok(None),
        }
    }

    fn emit_binary_inst(
        &self,
        out: &mut Vec<AsmInst>,
        op: BinaryOp,
        dst: VirtualReg,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<(), BackendError> {
        let dst_reg = self.select_reg_for_vreg(dst)?;
        if let Some((src, imm)) = commutative_imm_operand(op, lhs, rhs) {
            let src_reg = self.load_operand(out, src, None, &[])?;
            emit_commutative_binary_imm(op, out, dst_reg, src_reg, imm);
            return self.store_vreg(out, dst_reg, dst, &[]);
        }
        if let Some((src, imm)) = multiply_constant_operand(op, lhs, rhs) {
            let src_reg = self.load_operand(out, src, None, &[])?;
            emit_multiply_constant(out, dst_reg, src_reg, imm, &[]);
            return self.store_vreg(out, dst_reg, dst, &[]);
        }
        if let Some(imm) = rhs_imm_operand(op, rhs) {
            let lhs_reg = self.load_operand(out, lhs, None, &[])?;
            emit_rhs_binary_imm(op, out, dst_reg, lhs_reg, imm);
            return self.store_vreg(out, dst_reg, dst, &[]);
        }
        if let Some(divisor) = signed_div_rem_const_rhs(op, rhs) {
            let lhs_reg = self.load_operand(out, lhs, None, &[])?;
            emit_signed_div_rem_constant(op, out, dst_reg, lhs_reg, divisor);
            return self.store_vreg(out, dst_reg, dst, &[]);
        }

        let lhs_reg = self.load_binary_operand(out, lhs, &[dst_reg])?;
        let rhs_reg = self.load_binary_operand(out, rhs, &[dst_reg, lhs_reg])?;
        emit_binary(op, out, dst_reg, lhs_reg, rhs_reg);
        self.store_vreg(out, dst_reg, dst, &[])
    }

    fn emit_zero_memory(
        &mut self,
        out: &mut Vec<AsmInst>,
        block_label: &str,
        dst: &Address,
        size: usize,
    ) -> Result<(), BackendError> {
        if size == 0 {
            return Ok(());
        }
        if size % 4 != 0 {
            return Err(BackendError::lowering(
                "zero memory size must be a multiple of 4 bytes",
            ));
        }
        let size = i32::try_from(size)
            .map_err(|_| BackendError::lowering("zero memory size is too large"))?;
        let cursor = choose_scratch(&[]);
        let end = choose_scratch(&[cursor]);
        let remaining = choose_scratch(&[cursor, end]);
        let addr = self.lower_address(out, dst, &[])?;
        if cursor != addr.base {
            out.push(AsmInst::Mv {
                rd: cursor,
                rs: addr.base,
            });
        }
        emit_add_imm(out, end, cursor, size);
        let loop_label = format!("{block_label}_zero.{}", self.zero_memory_counter);
        self.zero_memory_counter += 1;
        out.push(AsmInst::Label(loop_label.clone()));
        out.push(AsmInst::Sw {
            rs: Reg::Zero,
            offset: addr.imm,
            base: cursor,
        });
        out.push(AsmInst::Addi {
            rd: cursor,
            rs: cursor,
            imm: 4,
        });
        out.push(AsmInst::Sub {
            rd: remaining,
            rs1: end,
            rs2: cursor,
        });
        out.push(AsmInst::Bnez {
            rs: remaining,
            label: loop_label,
        });
        Ok(())
    }

    fn load_operand(
        &self,
        out: &mut Vec<AsmInst>,
        operand: &Operand,
        dst: Option<Reg>,
        preserved: &[Reg],
    ) -> Result<Reg, BackendError> {
        match operand {
            Operand::Reg(reg) => match self.allocation.location(*reg)? {
                RegLocation::Phys(src) => {
                    if let Some(dst) = dst {
                        if src != dst {
                            out.push(AsmInst::Mv { rd: dst, rs: src });
                        }
                        Ok(dst)
                    } else {
                        Ok(src)
                    }
                }
                RegLocation::Spill => {
                    let dst = dst.unwrap_or_else(|| choose_scratch(preserved));
                    if let Some(value) = self.rematerialized.get(reg) {
                        self.emit_rematerialized_value(out, dst, value)?;
                        return Ok(dst);
                    }
                    let slot = self.frame.reg_slots.get(reg).copied().ok_or_else(|| {
                        BackendError::lowering(format!("missing spill slot for `{reg}`"))
                    })?;
                    self.load_stack(out, dst, slot.offset, preserved)?;
                    Ok(dst)
                }
            },
            Operand::Imm(value) => {
                let dst = match dst {
                    Some(dst) => dst,
                    None => {
                        if *value == 0 {
                            Reg::Zero
                        } else {
                            choose_scratch(preserved)
                        }
                    }
                };
                if dst != Reg::Zero {
                    out.push(AsmInst::Li {
                        rd: dst,
                        imm: *value,
                    });
                }
                Ok(dst)
            }
        }
    }

    fn load_binary_operand(
        &self,
        out: &mut Vec<AsmInst>,
        operand: &Operand,
        avoid: &[Reg],
    ) -> Result<Reg, BackendError> {
        if let Operand::Reg(reg) = operand {
            if let RegLocation::Phys(_) = self.allocation.location(*reg)? {
                return self.load_operand(out, operand, None, &[]);
            }
        }
        if matches!(operand, Operand::Imm(0)) {
            return self.load_operand(out, operand, None, &[]);
        }
        self.load_operand(out, operand, Some(choose_scratch(avoid)), avoid)
    }

    fn select_reg_for_vreg(&self, reg: VirtualReg) -> Result<Reg, BackendError> {
        match self.allocation.location(reg)? {
            RegLocation::Phys(reg) => Ok(reg),
            RegLocation::Spill => Ok(choose_scratch(&[])),
        }
    }

    fn lower_address(
        &self,
        out: &mut Vec<AsmInst>,
        address: &Address,
        preserved: &[Reg],
    ) -> Result<AddressOperand, BackendError> {
        let addr = match address {
            Address::Mem(mem) => match self.allocation.location(mem.base)? {
                RegLocation::Phys(base) => AddressOperand {
                    imm: mem.offset,
                    base,
                },
                RegLocation::Spill => {
                    if let Some(value) = self.rematerialized.get(&mem.base) {
                        match value {
                            RematerializedValue::StackObject(object) => {
                                let slot =
                                    self.frame.object_slots.get(object).copied().ok_or_else(
                                        || BackendError::lowering("missing stack object slot"),
                                    )?;
                                let offset =
                                    slot.offset.checked_add(mem.offset).ok_or_else(|| {
                                        BackendError::lowering("stack address offset overflow")
                                    })?;
                                return Ok(self.ensure_imm_i12(
                                    out,
                                    AddressOperand {
                                        imm: offset,
                                        base: Reg::Sp,
                                    },
                                    preserved,
                                ));
                            }
                            _ => {
                                let base = choose_scratch(preserved);
                                self.emit_rematerialized_value(out, base, value)?;
                                return Ok(self.ensure_imm_i12(
                                    out,
                                    AddressOperand {
                                        imm: mem.offset,
                                        base,
                                    },
                                    preserved,
                                ));
                            }
                        }
                    }
                    let slot = self
                        .frame
                        .reg_slots
                        .get(&mem.base)
                        .copied()
                        .ok_or_else(|| {
                            BackendError::lowering(format!("missing spill slot for `{}`", mem.base))
                        })?;
                    let offset = slot
                        .offset
                        .checked_add(mem.offset)
                        .ok_or_else(|| BackendError::lowering("stack address offset overflow"))?;
                    AddressOperand {
                        imm: offset,
                        base: Reg::Sp,
                    }
                }
            },
            Address::Object(object) => {
                let slot = self
                    .frame
                    .object_slots
                    .get(object)
                    .copied()
                    .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
                AddressOperand {
                    imm: slot.offset,
                    base: Reg::Sp,
                }
            }
            Address::Global(label) => {
                let addr = choose_scratch(preserved);
                out.push(AsmInst::La {
                    rd: addr,
                    label: label.clone(),
                });
                AddressOperand { imm: 0, base: addr }
            }
        };
        Ok(self.ensure_imm_i12(out, addr, preserved))
    }

    fn ensure_imm_i12(
        &self,
        out: &mut Vec<AsmInst>,
        addr: AddressOperand,
        preserved: &[Reg],
    ) -> AddressOperand {
        if fits_i12(addr.imm) {
            addr
        } else {
            let base = addr.base;
            let materialized = choose_scratch(preserved);
            let mut avoid = preserved.to_vec();
            avoid.extend([materialized, base]);
            let imm = choose_scratch(&avoid);
            out.push(AsmInst::Li {
                rd: imm,
                imm: addr.imm,
            });
            out.push(AsmInst::Add {
                rd: materialized,
                rs1: base,
                rs2: imm,
            });
            AddressOperand {
                imm: 0,
                base: materialized,
            }
        }
    }

    fn load_stack(
        &self,
        out: &mut Vec<AsmInst>,
        rd: Reg,
        offset: i32,
        preserved: &[Reg],
    ) -> Result<(), BackendError> {
        let addr = AddressOperand {
            imm: offset,
            base: Reg::Sp,
        };
        let addr = self.ensure_imm_i12(out, addr, preserved);
        out.push(AsmInst::Lw {
            rd,
            offset: addr.imm,
            base: addr.base,
        });
        Ok(())
    }

    fn store_stack(
        &self,
        out: &mut Vec<AsmInst>,
        rs: Reg,
        offset: i32,
        preserved: &[Reg],
    ) -> Result<(), BackendError> {
        let mut preserved = preserved.to_vec();
        preserved.push(rs);
        let addr = AddressOperand {
            imm: offset,
            base: Reg::Sp,
        };
        let addr = self.ensure_imm_i12(out, addr, &preserved);
        out.push(AsmInst::Sw {
            rs,
            offset: addr.imm,
            base: addr.base,
        });
        Ok(())
    }

    fn store_vreg(
        &self,
        out: &mut Vec<AsmInst>,
        src: Reg,
        vreg: VirtualReg,
        preserved: &[Reg],
    ) -> Result<(), BackendError> {
        match self.allocation.location(vreg)? {
            RegLocation::Phys(dst) => {
                if dst != src {
                    out.push(AsmInst::Mv { rd: dst, rs: src });
                }
                Ok(())
            }
            RegLocation::Spill => {
                if self.rematerialized.contains_key(&vreg) {
                    return Ok(());
                }
                let slot = self.frame.reg_slots.get(&vreg).copied().ok_or_else(|| {
                    BackendError::lowering(format!("missing spill slot for `{vreg}`"))
                })?;
                self.store_stack(out, src, slot.offset, preserved)?;
                Ok(())
            }
        }
    }

    fn spilled_rematerialized_value(
        &self,
        reg: VirtualReg,
    ) -> Result<Option<&RematerializedValue>, BackendError> {
        match self.allocation.location(reg)? {
            RegLocation::Phys(_) => Ok(None),
            RegLocation::Spill => Ok(self.rematerialized.get(&reg)),
        }
    }

    fn emit_rematerialized_value(
        &self,
        out: &mut Vec<AsmInst>,
        dst: Reg,
        value: &RematerializedValue,
    ) -> Result<(), BackendError> {
        match value {
            RematerializedValue::Imm(value) => {
                out.push(AsmInst::Li {
                    rd: dst,
                    imm: *value,
                });
            }
            RematerializedValue::Label(label) => {
                out.push(AsmInst::La {
                    rd: dst,
                    label: label.clone(),
                });
            }
            RematerializedValue::StackObject(object) => {
                let slot = self
                    .frame
                    .object_slots
                    .get(object)
                    .copied()
                    .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
                emit_add_imm(out, dst, Reg::Sp, slot.offset);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct LayoutSegment {
    label: String,
    insts: Vec<AsmInst>,
}

fn layout_function_body(
    function_label: &str,
    blocks: Vec<AsmBlock>,
    epilogue_label: String,
    epilogue: Vec<AsmInst>,
) -> Result<Vec<AsmInst>, BackendError> {
    let mut segments = blocks
        .into_iter()
        .map(|block| LayoutSegment {
            label: block.label,
            insts: block.insts,
        })
        .collect::<Vec<_>>();
    segments.push(LayoutSegment {
        label: epilogue_label,
        insts: epilogue,
    });

    optimize_fallthrough_branches(&mut segments);

    let mut body = Vec::new();
    for segment in segments {
        body.push(AsmInst::Label(segment.label));
        body.extend(segment.insts);
    }
    relax_long_jumps(function_label, &mut body)?;
    Ok(body)
}

fn optimize_fallthrough_branches(segments: &mut [LayoutSegment]) {
    for index in (0..segments.len()).rev() {
        if invert_branch_to_fallthrough(segments, index) {
            continue;
        }
        if jumps_to_fallthrough_label(segments, index) {
            segments[index].insts.pop();
        }
    }
}

fn invert_branch_to_fallthrough(segments: &mut [LayoutSegment], index: usize) -> bool {
    let insts = &segments[index].insts;
    let [.., branch, AsmInst::J { label: else_label }] = insts.as_slice() else {
        return false;
    };
    let Some(then_label) = conditional_branch_label(branch) else {
        return false;
    };
    if !label_is_fallthrough(segments, index, then_label) {
        return false;
    }

    let branch_index = segments[index].insts.len() - 2;
    let inverted = invert_conditional_branch(branch, else_label.clone())
        .expect("conditional branch label was recognized above");
    segments[index].insts[branch_index] = inverted;
    segments[index].insts.pop();
    true
}

fn jumps_to_fallthrough_label(segments: &[LayoutSegment], index: usize) -> bool {
    let Some(AsmInst::J { label }) = segments[index].insts.last() else {
        return false;
    };

    label_is_fallthrough(segments, index, label)
}

fn label_is_fallthrough(segments: &[LayoutSegment], index: usize, label: &str) -> bool {
    for segment in segments.iter().skip(index + 1) {
        if segment.label == label {
            return true;
        }
        if !segment.insts.is_empty() {
            break;
        }
    }
    false
}

fn conditional_branch_label(inst: &AsmInst) -> Option<&str> {
    match inst {
        AsmInst::Bnez { label, .. }
        | AsmInst::Beqz { label, .. }
        | AsmInst::Beq { label, .. }
        | AsmInst::Bne { label, .. }
        | AsmInst::Blt { label, .. }
        | AsmInst::Bge { label, .. } => Some(label),
        _ => None,
    }
}

fn invert_conditional_branch(inst: &AsmInst, label: String) -> Option<AsmInst> {
    match inst {
        AsmInst::Bnez { rs, .. } => Some(AsmInst::Beqz { rs: *rs, label }),
        AsmInst::Beqz { rs, .. } => Some(AsmInst::Bnez { rs: *rs, label }),
        AsmInst::Beq { rs1, rs2, .. } => Some(AsmInst::Bne {
            rs1: *rs1,
            rs2: *rs2,
            label,
        }),
        AsmInst::Bne { rs1, rs2, .. } => Some(AsmInst::Beq {
            rs1: *rs1,
            rs2: *rs2,
            label,
        }),
        AsmInst::Blt { rs1, rs2, .. } => Some(AsmInst::Bge {
            rs1: *rs1,
            rs2: *rs2,
            label,
        }),
        AsmInst::Bge { rs1, rs2, .. } => Some(AsmInst::Blt {
            rs1: *rs1,
            rs2: *rs2,
            label,
        }),
        _ => None,
    }
}

fn relax_long_jumps(function_label: &str, body: &mut Vec<AsmInst>) -> Result<(), BackendError> {
    let mut next_label_index = 0usize;
    loop {
        let inst_offsets = inst_offsets(body);
        let label_offsets = label_offsets(body, &inst_offsets);
        let mut changed = false;
        let mut index = 0usize;

        while index < body.len() {
            match body[index].clone() {
                AsmInst::Bnez { label, .. }
                | AsmInst::Beqz { label, .. }
                | AsmInst::Beq { label, .. }
                | AsmInst::Bne { label, .. }
                | AsmInst::Blt { label, .. }
                | AsmInst::Bge { label, .. } => {
                    let distance = jump_distance(inst_offsets[index], &label, &label_offsets)?;
                    if !(-BRANCH_RANGE_BYTES..BRANCH_RANGE_BYTES).contains(&distance) {
                        let skip = format!(".L{function_label}_long_branch.{next_label_index}");
                        next_label_index += 1;
                        let inverted = invert_conditional_branch(&body[index], skip.clone())
                            .expect("matched conditional branch above");
                        body.splice(
                            index..=index,
                            [inverted, AsmInst::J { label }, AsmInst::Label(skip)],
                        );
                        changed = true;
                        index += 3;
                    } else {
                        index += 1;
                    }
                }
                AsmInst::J { label } => {
                    let distance = jump_distance(inst_offsets[index], &label, &label_offsets)?;
                    if !(-JUMP_RANGE_BYTES..JUMP_RANGE_BYTES).contains(&distance) {
                        let scratch = choose_scratch(&[]);
                        body.splice(
                            index..=index,
                            [
                                AsmInst::La { rd: scratch, label },
                                AsmInst::Jr { rs: scratch },
                            ],
                        );
                        changed = true;
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                _ => index += 1,
            }
        }

        if !changed {
            break;
        }
    }
    Ok(())
}

fn inst_offsets(body: &[AsmInst]) -> Vec<i32> {
    let mut offset = 0i32;
    body.iter()
        .map(|inst| {
            let inst_offset = offset;
            offset += estimated_inst_size(inst);
            inst_offset
        })
        .collect()
}

fn label_offsets(body: &[AsmInst], inst_offsets: &[i32]) -> HashMap<String, i32> {
    body.iter()
        .zip(inst_offsets)
        .filter_map(|(inst, inst_offset)| match inst {
            AsmInst::Label(label) => Some((label.clone(), *inst_offset)),
            _ => None,
        })
        .collect()
}

fn jump_distance(
    inst_offset: i32,
    label: &str,
    label_offsets: &HashMap<String, i32>,
) -> Result<i32, BackendError> {
    let target = label_offsets
        .get(label)
        .copied()
        .ok_or_else(|| BackendError::lowering(format!("unknown jump target `{label}`")))?;
    target
        .checked_sub(inst_offset)
        .ok_or_else(|| BackendError::lowering("jump target distance overflow"))
}

fn estimated_inst_size(inst: &AsmInst) -> i32 {
    match inst {
        AsmInst::Label(_) => 0,
        AsmInst::Li { .. } | AsmInst::La { .. } | AsmInst::Call { .. } => 8,
        _ => 4,
    }
}

#[derive(Clone, Copy)]
struct AddressOperand {
    imm: i32,
    base: Reg,
}

fn emit_compare_branch(out: &mut Vec<AsmInst>, op: CompareOp, lhs: Reg, rhs: Reg, label: String) {
    match op {
        CompareOp::Eq => out.push(AsmInst::Beq {
            rs1: lhs,
            rs2: rhs,
            label,
        }),
        CompareOp::NotEq => out.push(AsmInst::Bne {
            rs1: lhs,
            rs2: rhs,
            label,
        }),
        CompareOp::Lt => out.push(AsmInst::Blt {
            rs1: lhs,
            rs2: rhs,
            label,
        }),
        CompareOp::Ge => out.push(AsmInst::Bge {
            rs1: lhs,
            rs2: rhs,
            label,
        }),
        CompareOp::Gt => out.push(AsmInst::Blt {
            rs1: rhs,
            rs2: lhs,
            label,
        }),
        CompareOp::Le => out.push(AsmInst::Bge {
            rs1: rhs,
            rs2: lhs,
            label,
        }),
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

fn commutative_imm_operand<'a>(
    op: BinaryOp,
    lhs: &'a Operand,
    rhs: &'a Operand,
) -> Option<(&'a Operand, i32)> {
    if !matches!(
        op,
        BinaryOp::Add | BinaryOp::And | BinaryOp::Or | BinaryOp::Xor
    ) {
        return None;
    }
    let (src, imm) = match (lhs, rhs) {
        (src, Operand::Imm(imm)) => Some((src, *imm)),
        (Operand::Imm(imm), src) => Some((src, *imm)),
        _ => None,
    }?;
    fits_i12(imm).then_some((src, imm))
}

fn emit_commutative_binary_imm(op: BinaryOp, out: &mut Vec<AsmInst>, dst: Reg, src: Reg, imm: i32) {
    match op {
        BinaryOp::Add => out.push(AsmInst::Addi {
            rd: dst,
            rs: src,
            imm,
        }),
        BinaryOp::And => out.push(AsmInst::Andi {
            rd: dst,
            rs: src,
            imm,
        }),
        BinaryOp::Or => out.push(AsmInst::Ori {
            rd: dst,
            rs: src,
            imm,
        }),
        BinaryOp::Xor => out.push(AsmInst::Xori {
            rd: dst,
            rs: src,
            imm,
        }),
        _ => unreachable!("unsupported commutative immediate binary op"),
    }
}

fn emit_multiply_power_of_two(out: &mut Vec<AsmInst>, dst: Reg, src: Reg, power: PowerOfTwo) {
    out.push(AsmInst::Slli {
        rd: dst,
        rs: src,
        imm: power.shift,
    });
    if power.negative {
        out.push(AsmInst::Sub {
            rd: dst,
            rs1: Reg::Zero,
            rs2: dst,
        });
    }
}

fn multiply_constant_operand<'a>(
    op: BinaryOp,
    lhs: &'a Operand,
    rhs: &'a Operand,
) -> Option<(&'a Operand, i32)> {
    if op != BinaryOp::Mul {
        return None;
    }
    match (lhs, rhs) {
        (src, Operand::Imm(imm)) | (Operand::Imm(imm), src) => Some((src, *imm)),
        _ => None,
    }
}

fn emit_multiply_constant(out: &mut Vec<AsmInst>, dst: Reg, src: Reg, imm: i32, preserved: &[Reg]) {
    if imm == 0 {
        out.push(AsmInst::Li { rd: dst, imm: 0 });
        return;
    }

    let mut terms = csd_terms(imm);
    terms.reverse();
    if terms.len() == 1 {
        emit_multiply_power_of_two(out, dst, src, terms[0]);
        return;
    }
    if terms.len() > MAX_CSD_MUL_TERMS {
        let mut avoid = preserved.to_vec();
        avoid.push(src);
        let imm_reg = choose_scratch(&avoid);
        out.push(AsmInst::Li { rd: imm_reg, imm });
        out.push(AsmInst::Mul {
            rd: dst,
            rs1: src,
            rs2: imm_reg,
        });
        return;
    }

    let mut acc = src;
    let mut avoid = preserved.to_vec();
    avoid.push(src);
    let scratch = choose_scratch(&avoid);

    let first = terms[0];
    if first.negative {
        out.push(AsmInst::Sub {
            rd: scratch,
            rs1: Reg::Zero,
            rs2: src,
        });
        acc = scratch;
    }

    let mut current_shift = first.shift;
    for term in terms.iter().copied().skip(1) {
        out.push(AsmInst::Slli {
            rd: scratch,
            rs: acc,
            imm: current_shift - term.shift,
        });
        if term.negative {
            out.push(AsmInst::Sub {
                rd: scratch,
                rs1: scratch,
                rs2: src,
            });
        } else {
            out.push(AsmInst::Add {
                rd: scratch,
                rs1: scratch,
                rs2: src,
            });
        }
        acc = scratch;
        current_shift = term.shift;
    }

    if current_shift != 0 {
        out.push(AsmInst::Slli {
            rd: dst,
            rs: acc,
            imm: current_shift,
        });
    } else if acc != dst {
        match out.last_mut() {
            Some(AsmInst::Add { rd, .. } | AsmInst::Sub { rd, .. }) => *rd = dst,
            _ => unreachable!("last CSD multiply instruction must write the accumulator"),
        }
    }
}

fn rhs_imm_operand(op: BinaryOp, rhs: &Operand) -> Option<i32> {
    let Operand::Imm(imm) = rhs else {
        return None;
    };
    (matches!(op, BinaryOp::Shl | BinaryOp::Shr | BinaryOp::Sar) && fits_shamt5(*imm))
        .then_some(*imm)
}

fn emit_rhs_binary_imm(op: BinaryOp, out: &mut Vec<AsmInst>, dst: Reg, lhs: Reg, imm: i32) {
    match op {
        BinaryOp::Shl => out.push(AsmInst::Slli {
            rd: dst,
            rs: lhs,
            imm,
        }),
        BinaryOp::Shr => out.push(AsmInst::Srli {
            rd: dst,
            rs: lhs,
            imm,
        }),
        BinaryOp::Sar => out.push(AsmInst::Srai {
            rd: dst,
            rs: lhs,
            imm,
        }),
        _ => unreachable!("unsupported rhs immediate binary op"),
    }
}

fn signed_div_rem_const_rhs(op: BinaryOp, rhs: &Operand) -> Option<i32> {
    let Operand::Imm(imm) = rhs else {
        return None;
    };
    (matches!(op, BinaryOp::Div | BinaryOp::Mod) && *imm != 0).then_some(*imm)
}

fn emit_signed_div_rem_constant(
    op: BinaryOp,
    out: &mut Vec<AsmInst>,
    dst: Reg,
    lhs: Reg,
    divisor: i32,
) {
    match op {
        BinaryOp::Div => emit_signed_div_constant_quotient(out, dst, lhs, divisor),
        BinaryOp::Mod => {
            if divisor == 1 || divisor == -1 {
                out.push(AsmInst::Li { rd: dst, imm: 0 });
                return;
            }

            let quotient = if dst == lhs {
                choose_scratch(&[dst, lhs])
            } else {
                dst
            };
            emit_signed_div_constant_quotient(out, quotient, lhs, divisor);

            let product = if dst == lhs {
                choose_scratch(&[lhs, quotient])
            } else {
                dst
            };
            emit_multiply_constant(out, product, quotient, divisor, &[lhs]);
            out.push(AsmInst::Sub {
                rd: dst,
                rs1: lhs,
                rs2: product,
            });
        }
        _ => unreachable!("unsupported signed constant div/rem"),
    }
}

fn emit_signed_div_constant_quotient(out: &mut Vec<AsmInst>, dst: Reg, lhs: Reg, divisor: i32) {
    if divisor == 1 {
        if dst != lhs {
            out.push(AsmInst::Mv { rd: dst, rs: lhs });
        }
        return;
    }
    if divisor == -1 {
        out.push(AsmInst::Sub {
            rd: dst,
            rs1: Reg::Zero,
            rs2: lhs,
        });
        return;
    }
    if let Some(power) = power_of_two(divisor) {
        emit_signed_div_power_of_two_quotient(out, dst, lhs, power);
        return;
    }

    let magic = signed_div_magic(divisor);
    let needs_lhs_correction =
        (divisor > 0 && magic.multiplier < 0) || (divisor < 0 && magic.multiplier > 0);
    let quotient = if needs_lhs_correction && dst == lhs {
        choose_scratch(&[dst, lhs])
    } else {
        dst
    };
    let magic_reg = choose_scratch(&[quotient, lhs]);
    out.push(AsmInst::Li {
        rd: magic_reg,
        imm: magic.multiplier,
    });
    out.push(AsmInst::Mulh {
        rd: quotient,
        rs1: lhs,
        rs2: magic_reg,
    });
    if divisor > 0 && magic.multiplier < 0 {
        out.push(AsmInst::Add {
            rd: quotient,
            rs1: quotient,
            rs2: lhs,
        });
    } else if divisor < 0 && magic.multiplier > 0 {
        out.push(AsmInst::Sub {
            rd: quotient,
            rs1: quotient,
            rs2: lhs,
        });
    }
    if magic.shift != 0 {
        out.push(AsmInst::Srai {
            rd: quotient,
            rs: quotient,
            imm: magic.shift,
        });
    }
    out.push(AsmInst::Srli {
        rd: magic_reg,
        rs: quotient,
        imm: 31,
    });
    out.push(AsmInst::Add {
        rd: quotient,
        rs1: quotient,
        rs2: magic_reg,
    });
    if quotient != dst {
        out.push(AsmInst::Mv {
            rd: dst,
            rs: quotient,
        });
    }
}

fn emit_signed_div_power_of_two_quotient(
    out: &mut Vec<AsmInst>,
    dst: Reg,
    lhs: Reg,
    power: PowerOfTwo,
) {
    let bias = if dst == lhs {
        choose_scratch(&[dst, lhs])
    } else {
        dst
    };
    out.push(AsmInst::Srai {
        rd: bias,
        rs: lhs,
        imm: 31,
    });
    out.push(AsmInst::Srli {
        rd: bias,
        rs: bias,
        imm: 32 - power.shift,
    });
    out.push(AsmInst::Add {
        rd: bias,
        rs1: lhs,
        rs2: bias,
    });
    out.push(AsmInst::Srai {
        rd: bias,
        rs: bias,
        imm: power.shift,
    });

    if power.negative {
        out.push(AsmInst::Sub {
            rd: dst,
            rs1: Reg::Zero,
            rs2: bias,
        });
    } else if bias != dst {
        out.push(AsmInst::Mv { rd: dst, rs: bias });
    }
}

fn emit_add_imm(out: &mut Vec<AsmInst>, rd: Reg, rs: Reg, imm: i32) {
    if fits_i12(imm) {
        out.push(AsmInst::Addi { rd, rs, imm });
    } else {
        let addr = choose_scratch(&[rs]);
        out.push(AsmInst::Li { rd: addr, imm });
        out.push(AsmInst::Add {
            rd,
            rs1: rs,
            rs2: addr,
        });
    }
}

fn phi_copy_temps(copies: &[PhiCopy]) -> Vec<Reg> {
    let mut temps = Vec::new();
    for copy in copies {
        let PhiCopySrc::Temp(temp) = copy.src else {
            continue;
        };
        if !temps.contains(&temp) {
            temps.push(temp);
        }
    }
    temps
}

fn choose_scratch(avoid: &[Reg]) -> Reg {
    [Reg::T0, Reg::T1, Reg::T2]
        .into_iter()
        .find(|reg| !avoid.contains(reg))
        .expect("at least one temporary register must be available")
}

fn fits_i12(value: i32) -> bool {
    (-2048..=2047).contains(&value)
}

fn fits_shamt5(value: i32) -> bool {
    (0..32).contains(&value)
}

#[derive(Clone, Copy)]
struct PowerOfTwo {
    shift: i32,
    negative: bool,
}

fn power_of_two(value: i32) -> Option<PowerOfTwo> {
    let magnitude = if value < 0 {
        -(value as i64)
    } else {
        value as i64
    };
    if magnitude > 1 && magnitude.count_ones() == 1 {
        Some(PowerOfTwo {
            shift: magnitude.trailing_zeros() as i32,
            negative: value < 0,
        })
    } else {
        None
    }
}

fn csd_terms(value: i32) -> Vec<PowerOfTwo> {
    let value_negative = value < 0;
    let mut magnitude = if value_negative {
        -(value as i64)
    } else {
        value as i64
    };
    let mut shift = 0;
    let mut terms = Vec::new();

    while magnitude != 0 {
        if magnitude & 1 == 0 {
            magnitude >>= 1;
            shift += 1;
            continue;
        }

        let digit = if magnitude == 1 || magnitude & 3 == 1 {
            1
        } else {
            -1
        };
        terms.push(PowerOfTwo {
            shift,
            negative: if digit > 0 {
                value_negative
            } else {
                !value_negative
            },
        });
        magnitude -= digit;
        magnitude >>= 1;
        shift += 1;
    }

    terms
}

#[derive(Clone, Copy)]
struct SignedDivMagic {
    multiplier: i32,
    shift: i32,
}

fn signed_div_magic(divisor: i32) -> SignedDivMagic {
    let absolute_divisor = if divisor < 0 {
        -(divisor as i64)
    } else {
        divisor as i64
    } as u64;
    let two31 = 1u64 << 31;
    let t = two31 + u64::from(divisor < 0);
    let anc = t - 1 - (t % absolute_divisor);
    let mut p = 31u32;
    let mut q1 = two31 / anc;
    let mut r1 = two31 - q1 * anc;
    let mut q2 = two31 / absolute_divisor;
    let mut r2 = two31 - q2 * absolute_divisor;

    loop {
        p += 1;
        q1 *= 2;
        r1 *= 2;
        if r1 >= anc {
            q1 += 1;
            r1 -= anc;
        }
        q2 *= 2;
        r2 *= 2;
        if r2 >= absolute_divisor {
            q2 += 1;
            r2 -= absolute_divisor;
        }

        let delta = absolute_divisor - r2;
        if q1 >= delta && !(q1 == delta && r1 == 0) {
            break;
        }
    }

    let mut multiplier = (q2 + 1) as u32 as i32;
    if divisor < 0 {
        multiplier = multiplier.wrapping_neg();
    }

    SignedDivMagic {
        multiplier,
        shift: (p - 32) as i32,
    }
}
