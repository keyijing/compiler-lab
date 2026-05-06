use std::collections::HashMap;

use crate::backend::asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg};
use crate::backend::error::BackendError;
use crate::backend::frame::{FrameInfo, layout_frame};
use crate::backend::regalloc::{AllocatedProgram, FunctionAllocation, RegLocation};
use crate::ir::{
    Address, BinaryOp, Block, Data, Function, Global, Inst, LoadSource, Mem, Operand, Program,
    Section, VirtualReg,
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
            for incoming in incoming {
                phi_copies
                    .entry((incoming.pred.clone(), block.label.clone()))
                    .or_default()
                    .push((*dst, incoming.value.clone()));
            }
        }
    }

    FunctionEmitter {
        function,
        allocation,
        frame: layout_frame(function, allocation)?,
        phi_copies,
        exit_label: format!(".L{}_exit", function.label),
    }
    .emit()
}

struct FunctionEmitter<'a> {
    function: &'a Function,
    allocation: &'a FunctionAllocation,
    frame: FrameInfo,
    phi_copies: PhiCopies,
    exit_label: String,
}

impl FunctionEmitter<'_> {
    fn emit(self) -> Result<AsmFunction, BackendError> {
        let prologue = self.emit_prologue()?;
        let blocks = self
            .function
            .blocks
            .iter()
            .map(|block| self.emit_block(block))
            .collect::<Result<Vec<_>, _>>()?;
        let epilogue = self.emit_epilogue()?;

        Ok(AsmFunction {
            label: self.function.label.clone(),
            prologue,
            blocks,
            epilogue_label: self.exit_label.clone(),
            epilogue,
        })
    }

    fn emit_prologue(&self) -> Result<Vec<AsmInst>, BackendError> {
        let mut prologue = Vec::new();
        if self.frame.size != 0 {
            emit_add_imm(&mut prologue, Reg::Sp, Reg::Sp, -self.frame.size);
        }
        if let Some(slot) = self.frame.ra_slot {
            emit_store_stack(&mut prologue, Reg::Ra, slot.offset);
        }
        for reg in &self.allocation.used_callee_saved {
            let slot = self
                .frame
                .saved_reg_slots
                .get(reg)
                .copied()
                .ok_or_else(|| BackendError::lowering("missing saved-register stack slot"))?;
            emit_store_stack(&mut prologue, *reg, slot.offset);
        }
        for (index, param) in self.function.params.iter().copied().enumerate() {
            if index < ARG_REGS.len() {
                self.store_vreg(&mut prologue, ARG_REGS[index], param)?;
            } else {
                let dst = self.select_reg_for_vreg(param)?;
                emit_load_stack(
                    &mut prologue,
                    dst,
                    self.frame.size + ((index - ARG_REGS.len()) as i32) * 4,
                );
                self.store_vreg(&mut prologue, dst, param)?;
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
            emit_load_stack(&mut epilogue, *reg, slot.offset);
        }
        if let Some(slot) = self.frame.ra_slot {
            emit_load_stack(&mut epilogue, Reg::Ra, slot.offset);
        }
        if self.frame.size != 0 {
            emit_add_imm(&mut epilogue, Reg::Sp, Reg::Sp, self.frame.size);
        }
        epilogue.push(AsmInst::Ret);
        Ok(epilogue)
    }

    fn emit_block(&self, block: &Block) -> Result<AsmBlock, BackendError> {
        let mut insts = Vec::new();
        for inst in &block.insts {
            self.emit_inst(&block.label, inst, &mut insts)?;
        }
        Ok(AsmBlock {
            label: block.label.clone(),
            insts,
        })
    }

    fn emit_inst(
        &self,
        block_label: &str,
        inst: &Inst,
        out: &mut Vec<AsmInst>,
    ) -> Result<(), BackendError> {
        match inst {
            Inst::Phi { .. } => Ok(()),
            Inst::Load { dst, src } => {
                let dst_reg = self.select_reg_for_vreg(*dst)?;
                match src {
                    LoadSource::Imm(value) => out.push(AsmInst::Li {
                        rd: dst_reg,
                        imm: *value,
                    }),
                    LoadSource::Address(address) => {
                        match address {
                            Address::Mem(mem) => {
                                if let RegLocation::Phys(base) =
                                    self.allocation.location(mem.base)?
                                    && fits_i12(mem.offset)
                                {
                                    out.push(AsmInst::Lw {
                                        rd: dst_reg,
                                        offset: mem.offset,
                                        base,
                                    });
                                } else {
                                    self.load_mem_addr(out, mem, dst_reg, ScratchRegs::none())?;
                                    out.push(AsmInst::Lw {
                                        rd: dst_reg,
                                        offset: 0,
                                        base: dst_reg,
                                    });
                                }
                            }
                            Address::Object(object) => {
                                let slot =
                                    self.frame.object_slots.get(object).copied().ok_or_else(
                                        || BackendError::lowering("missing stack object slot"),
                                    )?;
                                emit_load_stack(out, dst_reg, slot.offset);
                            }
                            Address::Global(label) => {
                                out.push(AsmInst::La {
                                    rd: dst_reg,
                                    label: label.clone(),
                                });
                                out.push(AsmInst::Lw {
                                    rd: dst_reg,
                                    offset: 0,
                                    base: dst_reg,
                                });
                            }
                        }
                    }
                    LoadSource::Label(label) => out.push(AsmInst::La {
                        rd: dst_reg,
                        label: label.clone(),
                    }),
                }
                self.store_vreg(out, dst_reg, *dst)
            }
            Inst::AddrOf { dst, src } => {
                let dst_reg = self.select_reg_for_vreg(*dst)?;
                let slot = self
                    .frame
                    .object_slots
                    .get(src)
                    .copied()
                    .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
                emit_add_imm(out, dst_reg, Reg::Sp, slot.offset);
                self.store_vreg(out, dst_reg, *dst)
            }
            Inst::Store { dst, src } => {
                let src_reg = self.select_reg_for_operand(src, None)?;
                self.load_operand(out, src, src_reg)?;
                match dst {
                    Address::Mem(mem) => {
                        if let RegLocation::Phys(base) = self.allocation.location(mem.base)?
                            && fits_i12(mem.offset)
                        {
                            out.push(AsmInst::Sw {
                                rs: src_reg,
                                offset: mem.offset,
                                base,
                            });
                            return Ok(());
                        }
                        let preserved = [src_reg];
                        let scratch = ScratchRegs::preserving(&preserved);
                        let addr = scratch.choose(&[]);
                        self.load_mem_addr(out, mem, addr, scratch)?;
                        out.push(AsmInst::Sw {
                            rs: src_reg,
                            offset: 0,
                            base: addr,
                        });
                        Ok(())
                    }
                    Address::Object(object) => {
                        let slot = self
                            .frame
                            .object_slots
                            .get(object)
                            .copied()
                            .ok_or_else(|| BackendError::lowering("missing stack object slot"))?;
                        emit_store_stack(out, src_reg, slot.offset);
                        Ok(())
                    }
                    Address::Global(label) => {
                        let preserved = [src_reg];
                        let scratch = ScratchRegs::preserving(&preserved);
                        let addr = scratch.choose(&[]);
                        out.push(AsmInst::La {
                            rd: addr,
                            label: label.clone(),
                        });
                        out.push(AsmInst::Sw {
                            rs: src_reg,
                            offset: 0,
                            base: addr,
                        });
                        Ok(())
                    }
                }
            }
            Inst::Binary { op, dst, lhs, rhs } => self.emit_binary_inst(out, *op, *dst, lhs, rhs),
            Inst::Branch {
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
                let cond_reg = self.select_reg_for_operand(cond, None)?;
                self.load_operand(out, cond, cond_reg)?;
                out.push(AsmInst::Bnez {
                    rs: cond_reg,
                    label: then_bb.clone(),
                });
                out.push(AsmInst::J {
                    label: else_bb.clone(),
                });
                Ok(())
            }
            Inst::Jump { target: jump_dst } => {
                self.emit_phi_copies(out, block_label, jump_dst)?;
                out.push(AsmInst::J {
                    label: jump_dst.clone(),
                });
                Ok(())
            }
            Inst::Call { dst, callee, args } => {
                for (index, arg) in args.iter().enumerate().take(ARG_REGS.len()) {
                    self.load_operand(out, arg, ARG_REGS[index])?;
                }
                for (index, arg) in args.iter().enumerate().skip(ARG_REGS.len()) {
                    let arg_reg = self.select_reg_for_operand(arg, None)?;
                    self.load_operand(out, arg, arg_reg)?;
                    emit_store_stack(out, arg_reg, ((index - ARG_REGS.len()) as i32) * 4);
                }
                out.push(AsmInst::Call {
                    label: callee.clone(),
                });
                if let Some(dst) = dst {
                    self.store_vreg(out, Reg::A0, *dst)?;
                }
                Ok(())
            }
            Inst::Ret { value } => {
                if let Some(value) = value.as_ref() {
                    self.load_operand(out, value, Reg::A0)?;
                }
                out.push(AsmInst::J {
                    label: self.exit_label.clone(),
                });
                Ok(())
            }
        }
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
        for (dst, src) in edge_copies {
            let preferred_dst = match self.allocation.location(*dst)? {
                RegLocation::Phys(reg) => Some(reg),
                RegLocation::Spill => None,
            };
            let src_reg = self.select_reg_for_operand(src, preferred_dst)?;
            self.load_operand(out, src, src_reg)?;
            self.store_vreg(out, src_reg, *dst)?;
        }
        Ok(())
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
        let lhs_reg = match lhs {
            Operand::Reg(reg) => match self.allocation.location(*reg)? {
                RegLocation::Phys(reg) => reg,
                RegLocation::Spill => ScratchRegs::none().choose(&[dst_reg]),
            },
            Operand::Imm(_) => ScratchRegs::none().choose(&[dst_reg]),
        };
        let rhs_reg = match rhs {
            Operand::Reg(reg) => match self.allocation.location(*reg)? {
                RegLocation::Phys(reg) => reg,
                RegLocation::Spill => ScratchRegs::none().choose(&[dst_reg, lhs_reg]),
            },
            Operand::Imm(_) => ScratchRegs::none().choose(&[dst_reg, lhs_reg]),
        };

        self.load_operand(out, lhs, lhs_reg)?;
        self.load_operand(out, rhs, rhs_reg)?;
        emit_binary(op, out, dst_reg, lhs_reg, rhs_reg);
        self.store_vreg(out, dst_reg, dst)
    }

    fn load_operand(
        &self,
        out: &mut Vec<AsmInst>,
        operand: &Operand,
        dst: Reg,
    ) -> Result<Reg, BackendError> {
        match operand {
            Operand::Reg(reg) => match self.allocation.location(*reg)? {
                RegLocation::Phys(src) => {
                    if src != dst {
                        out.push(AsmInst::Mv { rd: dst, rs: src });
                    }
                    Ok(dst)
                }
                RegLocation::Spill => {
                    let slot = self.frame.reg_slots.get(reg).copied().ok_or_else(|| {
                        BackendError::lowering(format!("missing spill slot for `{reg}`"))
                    })?;
                    emit_load_stack_with_scratch(out, dst, slot.offset, ScratchRegs::none());
                    Ok(dst)
                }
            },
            Operand::Imm(value) => {
                out.push(AsmInst::Li {
                    rd: dst,
                    imm: *value,
                });
                Ok(dst)
            }
        }
    }

    fn select_reg_for_operand(
        &self,
        operand: &Operand,
        preferred: Option<Reg>,
    ) -> Result<Reg, BackendError> {
        match operand {
            Operand::Reg(reg) => match self.allocation.location(*reg)? {
                RegLocation::Phys(reg) => Ok(reg),
                RegLocation::Spill => {
                    Ok(preferred.unwrap_or_else(|| ScratchRegs::none().choose(&[])))
                }
            },
            Operand::Imm(_) => Ok(preferred.unwrap_or_else(|| ScratchRegs::none().choose(&[]))),
        }
    }

    fn select_reg_for_vreg(&self, reg: VirtualReg) -> Result<Reg, BackendError> {
        match self.allocation.location(reg)? {
            RegLocation::Phys(reg) => Ok(reg),
            RegLocation::Spill => Ok(ScratchRegs::none().choose(&[])),
        }
    }

    fn load_mem_addr(
        &self,
        out: &mut Vec<AsmInst>,
        mem: &Mem,
        dst: Reg,
        scratch: ScratchRegs<'_>,
    ) -> Result<(), BackendError> {
        match self.allocation.location(mem.base)? {
            RegLocation::Phys(src) => {
                if src != dst {
                    out.push(AsmInst::Mv { rd: dst, rs: src });
                }
            }
            RegLocation::Spill => {
                let slot = self
                    .frame
                    .reg_slots
                    .get(&mem.base)
                    .copied()
                    .ok_or_else(|| {
                        BackendError::lowering(format!("missing spill slot for `{}`", mem.base))
                    })?;
                emit_load_stack_with_scratch(out, dst, slot.offset, scratch);
            }
        }
        if mem.offset != 0 {
            emit_add_imm_with_scratch(out, dst, dst, mem.offset, scratch);
        }
        Ok(())
    }

    fn store_vreg(
        &self,
        out: &mut Vec<AsmInst>,
        src: Reg,
        vreg: VirtualReg,
    ) -> Result<(), BackendError> {
        match self.allocation.location(vreg)? {
            RegLocation::Phys(dst) => {
                if dst != src {
                    out.push(AsmInst::Mv { rd: dst, rs: src });
                }
                Ok(())
            }
            RegLocation::Spill => {
                let slot = self.frame.reg_slots.get(&vreg).copied().ok_or_else(|| {
                    BackendError::lowering(format!("missing spill slot for `{vreg}`"))
                })?;
                emit_store_stack(out, src, slot.offset);
                Ok(())
            }
        }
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
