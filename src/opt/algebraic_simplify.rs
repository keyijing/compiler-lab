use std::collections::HashMap;

use crate::ir::{Address, BinaryOp, Function, Inst, LoadSource, Mem, Operand, Program, VirtualReg};

pub(super) fn simplify_affine_registers(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let use_counts = count_uses(function);
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(VirtualReg::index)
            .max()
            .map_or(0, |reg| reg + 1);

        for block in &mut function.blocks {
            let mut affine_regs = function
                .params
                .iter()
                .copied()
                .map(|reg| (reg, Affine::identity(reg)))
                .collect::<HashMap<_, _>>();
            let old_insts = std::mem::take(&mut block.insts);
            let mut new_insts = Vec::with_capacity(old_insts.len());

            for inst in old_insts {
                let affine = inst_affine(&inst, &affine_regs);
                if let Some(affine) = affine
                    && let Some(dst) = inst_dst(&inst)
                {
                    let replacement =
                        lower_affine(dst, affine, &inst, &use_counts, &affine_regs, &mut next_reg);
                    let replacement = replacement.unwrap_or_else(|| vec![inst.clone()]);
                    changed |= replacement_changed(&inst, &replacement);
                    new_insts.extend(replacement);
                    affine_regs.insert(dst, affine.define_as(dst));
                    continue;
                }

                if let Some(replacement) =
                    lower_affine_address_inst(&inst, &use_counts, &affine_regs, &mut next_reg)
                {
                    changed = true;
                    new_insts.extend(replacement);
                    if let Some(dst) = inst_dst(&inst) {
                        affine_regs.insert(dst, Affine::identity(dst));
                    }
                    continue;
                }

                if let Some(dst) = inst_dst(&inst) {
                    affine_regs.insert(dst, Affine::identity(dst));
                }
                new_insts.push(inst);
            }

            block.insts = new_insts;
        }
    }

    changed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Affine {
    base: Option<VirtualReg>,
    scale: i32,
    offset: i32,
    scaled_reg: Option<VirtualReg>,
}

impl Affine {
    fn constant(value: i32) -> Self {
        Self {
            base: None,
            scale: 0,
            offset: value,
            scaled_reg: None,
        }
    }

    fn identity(reg: VirtualReg) -> Self {
        Self {
            base: Some(reg),
            scale: 1,
            offset: 0,
            scaled_reg: Some(reg),
        }
    }

    fn define_as(self, dst: VirtualReg) -> Self {
        if self.offset == 0 {
            Self {
                scaled_reg: Some(dst),
                ..self
            }
        } else {
            self
        }
    }

    fn add(self, rhs: Self) -> Option<Self> {
        match (self.base, rhs.base) {
            (None, None) => Some(Self::constant(self.offset.checked_add(rhs.offset)?)),
            (Some(_), None) => self.add_offset(rhs.offset),
            (None, Some(_)) => rhs.add_offset(self.offset),
            (Some(lhs_base), Some(rhs_base)) if lhs_base == rhs_base => {
                let scale = self.scale.checked_add(rhs.scale)?;
                let offset = self.offset.checked_add(rhs.offset)?;
                Some(Self {
                    base: if scale == 0 { None } else { Some(lhs_base) },
                    scale,
                    offset,
                    scaled_reg: pick_scaled_reg(scale, self, rhs),
                })
            }
            (Some(_), Some(_)) => None,
        }
    }

    fn sub(self, rhs: Self) -> Option<Self> {
        self.add(rhs.mul_const(-1)?)
    }

    fn mul_const(self, imm: i32) -> Option<Self> {
        let scale = self.scale.checked_mul(imm)?;
        let offset = self.offset.checked_mul(imm)?;
        Some(Self {
            base: if scale == 0 { None } else { self.base },
            scale,
            offset,
            scaled_reg: None,
        })
    }

    fn add_offset(self, imm: i32) -> Option<Self> {
        let offset = self.offset.checked_add(imm)?;
        Some(Self { offset, ..self })
    }

    fn is_identity_reg(self) -> bool {
        self.base.is_some() && self.scale == 1 && self.offset == 0
    }
}

fn inst_affine(inst: &Inst, affine_regs: &HashMap<VirtualReg, Affine>) -> Option<Affine> {
    match inst {
        Inst::Move { src, .. } => Some(reg_affine(*src, affine_regs)),
        Inst::Load {
            src: LoadSource::Imm(value),
            ..
        } => Some(Affine::constant(*value)),
        Inst::Binary { op, lhs, rhs, .. } => {
            let lhs = operand_affine(lhs, affine_regs);
            let rhs = operand_affine(rhs, affine_regs);
            match op {
                BinaryOp::Add => lhs.add(rhs),
                BinaryOp::Sub => lhs.sub(rhs),
                BinaryOp::Mul => match (lhs.base, rhs.base) {
                    (None, _) => rhs.mul_const(lhs.offset),
                    (_, None) => lhs.mul_const(rhs.offset),
                    (Some(_), Some(_)) => None,
                },
                BinaryOp::Div
                | BinaryOp::Mod
                | BinaryOp::And
                | BinaryOp::Or
                | BinaryOp::Xor
                | BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::Sar
                | BinaryOp::Lt
                | BinaryOp::Gt
                | BinaryOp::Le
                | BinaryOp::Ge
                | BinaryOp::Eq
                | BinaryOp::NotEq => None,
            }
        }
        Inst::Phi { .. }
        | Inst::Load { .. }
        | Inst::AddrOf { .. }
        | Inst::Store { .. }
        | Inst::Zero { .. }
        | Inst::Call { .. } => None,
    }
}

fn lower_affine(
    dst: VirtualReg,
    affine: Affine,
    original: &Inst,
    use_counts: &HashMap<VirtualReg, usize>,
    affine_regs: &HashMap<VirtualReg, Affine>,
    next_reg: &mut u32,
) -> Option<Vec<Inst>> {
    if let Some(inst) = lower_affine_one_inst(dst, affine) {
        return Some(vec![inst]);
    }

    let removable_source = original.uses().into_iter().any(|reg| {
        use_counts.get(&reg) == Some(&1) && !reg_affine(reg, affine_regs).is_identity_reg()
    });
    if !removable_source {
        return None;
    }

    let base = affine.base?;
    let scale_dst = affine.scaled_reg.unwrap_or_else(|| {
        let reg = VirtualReg(*next_reg);
        *next_reg += 1;
        reg
    });
    let mut insts = Vec::new();
    if affine.scaled_reg.is_none() {
        insts.push(scale_inst(scale_dst, base, affine.scale));
    }
    insts.push(offset_inst(dst, scale_dst, affine.offset));
    Some(insts)
}

fn lower_affine_address_inst(
    inst: &Inst,
    use_counts: &HashMap<VirtualReg, usize>,
    affine_regs: &HashMap<VirtualReg, Affine>,
    next_reg: &mut u32,
) -> Option<Vec<Inst>> {
    let mut prefix = Vec::new();
    let replacement = match inst {
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(mem)),
        } => Inst::Load {
            dst: *dst,
            src: LoadSource::Address(Address::Mem(lower_affine_mem(
                mem.clone(),
                use_counts,
                affine_regs,
                next_reg,
                &mut prefix,
            )?)),
        },
        Inst::Store {
            dst: Address::Mem(mem),
            src,
        } => Inst::Store {
            dst: Address::Mem(lower_affine_mem(
                mem.clone(),
                use_counts,
                affine_regs,
                next_reg,
                &mut prefix,
            )?),
            src: src.clone(),
        },
        Inst::Zero {
            dst: Address::Mem(mem),
            size,
        } => Inst::Zero {
            dst: Address::Mem(lower_affine_mem(
                mem.clone(),
                use_counts,
                affine_regs,
                next_reg,
                &mut prefix,
            )?),
            size: *size,
        },
        _ => return None,
    };

    prefix.push(replacement);
    Some(prefix)
}

fn lower_affine_mem(
    mem: Mem,
    use_counts: &HashMap<VirtualReg, usize>,
    affine_regs: &HashMap<VirtualReg, Affine>,
    next_reg: &mut u32,
    prefix: &mut Vec<Inst>,
) -> Option<Mem> {
    let affine = reg_affine(mem.base, affine_regs);
    if affine.is_identity_reg() || affine.offset == 0 {
        return None;
    }

    let offset = mem.offset.checked_add(affine.offset)?;
    if !fits_i12(offset) {
        return None;
    }
    if let Some(base) = affine.scaled_reg {
        return Some(Mem { base, offset });
    }

    if use_counts.get(&mem.base) != Some(&1) {
        return None;
    }

    let base = affine.base?;
    let scaled = VirtualReg(*next_reg);
    *next_reg += 1;
    prefix.push(scale_inst(scaled, base, affine.scale));
    Some(Mem {
        base: scaled,
        offset,
    })
}

fn lower_affine_one_inst(dst: VirtualReg, affine: Affine) -> Option<Inst> {
    match (affine.base, affine.scale, affine.offset) {
        (None, _, offset) => Some(Inst::Load {
            dst,
            src: LoadSource::Imm(offset),
        }),
        (Some(base), 1, 0) => Some(Inst::Move { dst, src: base }),
        (Some(base), scale, 0) => Some(scale_inst(dst, base, scale)),
        (Some(base), 1, offset) => Some(offset_inst(dst, base, offset)),
        (Some(base), -1, offset) => Some(Inst::Binary {
            op: BinaryOp::Sub,
            dst,
            lhs: Operand::Imm(offset),
            rhs: Operand::Reg(base),
        }),
        (Some(_), _, offset) => affine
            .scaled_reg
            .map(|scaled_reg| offset_inst(dst, scaled_reg, offset)),
    }
}

fn scale_inst(dst: VirtualReg, base: VirtualReg, scale: i32) -> Inst {
    if scale == -1 {
        Inst::Binary {
            op: BinaryOp::Sub,
            dst,
            lhs: Operand::Imm(0),
            rhs: Operand::Reg(base),
        }
    } else {
        Inst::Binary {
            op: BinaryOp::Mul,
            dst,
            lhs: Operand::Reg(base),
            rhs: Operand::Imm(scale),
        }
    }
}

fn offset_inst(dst: VirtualReg, base: VirtualReg, offset: i32) -> Inst {
    Inst::Binary {
        op: BinaryOp::Add,
        dst,
        lhs: Operand::Reg(base),
        rhs: Operand::Imm(offset),
    }
}

fn replacement_changed(original: &Inst, replacement: &[Inst]) -> bool {
    !matches!(replacement, [inst] if same_inst(original, inst))
}

fn same_inst(lhs: &Inst, rhs: &Inst) -> bool {
    match (lhs, rhs) {
        (
            Inst::Move {
                dst: lhs_dst,
                src: lhs_src,
            },
            Inst::Move {
                dst: rhs_dst,
                src: rhs_src,
            },
        ) => lhs_dst == rhs_dst && lhs_src == rhs_src,
        (
            Inst::Load {
                dst: lhs_dst,
                src: LoadSource::Imm(lhs_value),
            },
            Inst::Load {
                dst: rhs_dst,
                src: LoadSource::Imm(rhs_value),
            },
        ) => lhs_dst == rhs_dst && lhs_value == rhs_value,
        (
            Inst::Binary {
                op: lhs_op,
                dst: lhs_dst,
                lhs: lhs_lhs,
                rhs: lhs_rhs,
            },
            Inst::Binary {
                op: rhs_op,
                dst: rhs_dst,
                lhs: rhs_lhs,
                rhs: rhs_rhs,
            },
        ) => lhs_op == rhs_op && lhs_dst == rhs_dst && lhs_lhs == rhs_lhs && lhs_rhs == rhs_rhs,
        _ => false,
    }
}

fn pick_scaled_reg(scale: i32, lhs: Affine, rhs: Affine) -> Option<VirtualReg> {
    [lhs, rhs]
        .into_iter()
        .find(|affine| affine.scale == scale && affine.offset == 0)
        .and_then(|affine| affine.scaled_reg)
}

fn operand_affine(operand: &Operand, affine_regs: &HashMap<VirtualReg, Affine>) -> Affine {
    match operand {
        Operand::Reg(reg) => reg_affine(*reg, affine_regs),
        Operand::Imm(value) => Affine::constant(*value),
    }
}

fn reg_affine(reg: VirtualReg, affine_regs: &HashMap<VirtualReg, Affine>) -> Affine {
    affine_regs
        .get(&reg)
        .copied()
        .unwrap_or_else(|| Affine::identity(reg))
}

fn inst_dst(inst: &Inst) -> Option<VirtualReg> {
    match inst {
        Inst::Phi { dst, .. }
        | Inst::Move { dst, .. }
        | Inst::Load { dst, .. }
        | Inst::AddrOf { dst, .. }
        | Inst::Binary { dst, .. } => Some(*dst),
        Inst::Call { dst, .. } => *dst,
        Inst::Store { .. } | Inst::Zero { .. } => None,
    }
}

fn count_uses(function: &Function) -> HashMap<VirtualReg, usize> {
    let mut counts = HashMap::new();
    for block in &function.blocks {
        for inst in &block.insts {
            for reg in inst.uses() {
                *counts.entry(reg).or_insert(0) += 1;
            }
        }
        if let Some(terminator) = &block.terminator {
            for reg in terminator.uses() {
                *counts.entry(reg).or_insert(0) += 1;
            }
        }
    }
    counts
}

fn fits_i12(value: i32) -> bool {
    (-2048..=2047).contains(&value)
}
