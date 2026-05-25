use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, BranchCond, Function, Inst, LoadSource, Mem, Operand, PhiIncoming, Program,
    StoreDest, Terminator, VirtualReg, build_cfg,
};
use crate::opt::loops::{LoopAnalysis, LoopInfo, has_direct_preheader_jump};

pub(super) fn reduce_induction_variables(program: &mut Program) -> bool {
    let mut changed = false;

    for function in &mut program.functions {
        let loops = LoopAnalysis::new(function).natural_loops();
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(VirtualReg::index)
            .max()
            .map_or(0, |reg| reg + 1);

        for loop_info in loops {
            changed |= reduce_loop(function, &loop_info, &mut next_reg);
        }
    }

    changed
}

#[derive(Clone, Debug)]
struct BasicInduction {
    reg: VirtualReg,
    init: Operand,
    step: i32,
    latch: usize,
    update_reg: VirtualReg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Affine {
    iv: VirtualReg,
    scale: i32,
    offset: i32,
}

#[derive(Clone, Debug)]
struct Candidate {
    dst: VirtualReg,
    affine: Affine,
    induction: BasicInduction,
}

fn reduce_loop(function: &mut Function, loop_info: &LoopInfo, next_reg: &mut u32) -> bool {
    if !has_direct_preheader_jump(function, loop_info) {
        return false;
    }

    let Ok(cfg) = build_cfg(function) else {
        return false;
    };
    let predecessors = &cfg.predecessors[&loop_info.header];
    if predecessors.len() != 2 {
        return false;
    }

    let inductions = basic_inductions(function, loop_info, predecessors);
    if inductions.is_empty() {
        return false;
    }

    let def_insts = loop_def_insts(function, loop_info);
    let update_regs = inductions
        .iter()
        .map(|induction| induction.update_reg)
        .collect::<HashSet<_>>();
    let candidates = candidates(function, loop_info, &inductions, &def_insts, &update_regs);
    if candidates.is_empty() {
        return false;
    }

    let mut replacements = HashMap::new();
    let mut header_phis = Vec::new();
    let mut latch_updates = HashMap::<usize, Vec<Inst>>::new();
    let preheader_label = function.blocks[loop_info.preheader.0].label.clone();

    for candidate in candidates {
        let Some(delta) = candidate.induction.step.checked_mul(candidate.affine.scale) else {
            continue;
        };

        let reduced = VirtualReg(*next_reg);
        *next_reg += 1;
        let reduced_next = VirtualReg(*next_reg);
        *next_reg += 1;

        let Some(init) = lower_initial_value(
            function,
            loop_info.preheader.0,
            candidate.induction.init.clone(),
            candidate.affine,
            next_reg,
        ) else {
            continue;
        };
        let latch_label = function.blocks[candidate.induction.latch].label.clone();
        header_phis.push(Inst::Phi {
            dst: reduced,
            incoming: PhiIncoming::from([
                (preheader_label.clone(), init),
                (latch_label, Operand::Reg(reduced_next)),
            ]),
        });

        latch_updates
            .entry(candidate.induction.latch)
            .or_default()
            .push(add_const_inst(reduced_next, reduced, delta));
        replacements.insert(candidate.dst, reduced);
    }

    if replacements.is_empty() {
        return false;
    }

    insert_header_phis(function, loop_info.header.0, header_phis);
    for (latch, updates) in latch_updates {
        function.blocks[latch].insts.extend(updates);
    }
    replace_loop_uses(function, loop_info, &replacements);
    true
}

fn basic_inductions(
    function: &Function,
    loop_info: &LoopInfo,
    predecessors: &[crate::ir::BlockPosition],
) -> Vec<BasicInduction> {
    let preheader_label = &function.blocks[loop_info.preheader.0].label;
    let loop_predecessors = predecessors
        .iter()
        .copied()
        .filter(|pred| pred.0 != loop_info.preheader.0)
        .collect::<Vec<_>>();
    let [latch] = loop_predecessors.as_slice() else {
        return Vec::new();
    };
    if !matches!(
        function.blocks[latch.0].terminator,
        Some(Terminator::Jump { ref target }) if target == &function.blocks[loop_info.header.0].label
    ) {
        return Vec::new();
    }

    function.blocks[loop_info.header.0]
        .insts
        .iter()
        .filter_map(|inst| {
            let Inst::Phi { dst, incoming } = inst else {
                return None;
            };
            let init = incoming.get(preheader_label)?.clone();
            let latch_value = incoming.get(&function.blocks[latch.0].label)?;
            let Operand::Reg(update_reg) = latch_value else {
                return None;
            };
            let update = find_def(function, loop_info, *update_reg)?;
            let step = induction_step(update, *dst)?;
            if step == 0 {
                return None;
            }
            Some(BasicInduction {
                reg: *dst,
                init,
                step,
                latch: latch.0,
                update_reg: *update_reg,
            })
        })
        .collect()
}

fn candidates(
    function: &Function,
    loop_info: &LoopInfo,
    inductions: &[BasicInduction],
    def_insts: &HashMap<VirtualReg, Inst>,
    update_regs: &HashSet<VirtualReg>,
) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();

    for block in loop_info.sorted_blocks() {
        for inst in &function.blocks[block.0].insts {
            let Some(dst) = inst_dst(inst) else {
                continue;
            };
            if update_regs.contains(&dst) || !has_loop_use(function, loop_info, dst) {
                continue;
            }

            for induction in inductions {
                let mut visiting = HashSet::new();
                let Some(affine) = inst_affine(inst, induction.reg, def_insts, &mut visiting)
                else {
                    continue;
                };
                if affine.scale == 0 || (affine.scale == 1 && affine.offset == 0) {
                    continue;
                }
                if seen.insert((dst, affine)) {
                    candidates.push(Candidate {
                        dst,
                        affine,
                        induction: induction.clone(),
                    });
                }
                break;
            }
        }
    }

    candidates
}

fn induction_step(inst: &Inst, reg: VirtualReg) -> Option<i32> {
    match inst {
        Inst::Binary {
            op: BinaryOp::Add,
            lhs: Operand::Reg(lhs),
            rhs: Operand::Imm(step),
            ..
        }
        | Inst::Binary {
            op: BinaryOp::Add,
            lhs: Operand::Imm(step),
            rhs: Operand::Reg(lhs),
            ..
        } if *lhs == reg => Some(*step),
        Inst::Binary {
            op: BinaryOp::Sub,
            lhs: Operand::Reg(lhs),
            rhs: Operand::Imm(step),
            ..
        } if *lhs == reg => step.checked_neg(),
        _ => None,
    }
}

fn inst_affine(
    inst: &Inst,
    iv: VirtualReg,
    def_insts: &HashMap<VirtualReg, Inst>,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    match inst {
        Inst::Binary { op, lhs, rhs, .. } => {
            let lhs = operand_affine(lhs, iv, def_insts, visiting)?;
            let rhs = operand_affine(rhs, iv, def_insts, visiting)?;
            match op {
                BinaryOp::Add => lhs.add(rhs),
                BinaryOp::Sub => lhs.sub(rhs),
                BinaryOp::Mul => lhs.mul(rhs),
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
        Inst::Move { src, .. } => reg_affine(*src, iv, def_insts, visiting),
        Inst::Load {
            src: LoadSource::Imm(value),
            ..
        } => Some(Affine {
            iv,
            scale: 0,
            offset: *value,
        }),
        Inst::Phi { .. }
        | Inst::Load { .. }
        | Inst::AddrOf { .. }
        | Inst::Store { .. }
        | Inst::Zero { .. }
        | Inst::Call { .. } => None,
    }
}

fn operand_affine(
    operand: &Operand,
    iv: VirtualReg,
    def_insts: &HashMap<VirtualReg, Inst>,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    match operand {
        Operand::Imm(value) => Some(Affine {
            iv,
            scale: 0,
            offset: *value,
        }),
        Operand::Reg(reg) => reg_affine(*reg, iv, def_insts, visiting),
    }
}

fn reg_affine(
    reg: VirtualReg,
    iv: VirtualReg,
    def_insts: &HashMap<VirtualReg, Inst>,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    if reg == iv {
        return Some(Affine {
            iv,
            scale: 1,
            offset: 0,
        });
    }
    if !visiting.insert(reg) {
        return None;
    }
    let affine = def_insts
        .get(&reg)
        .and_then(|inst| inst_affine(inst, iv, def_insts, visiting));
    visiting.remove(&reg);
    affine
}

impl Affine {
    fn add(self, rhs: Self) -> Option<Self> {
        if self.iv != rhs.iv {
            return None;
        }
        Some(Self {
            iv: self.iv,
            scale: self.scale.checked_add(rhs.scale)?,
            offset: self.offset.checked_add(rhs.offset)?,
        })
    }

    fn sub(self, rhs: Self) -> Option<Self> {
        self.add(Self {
            scale: rhs.scale.checked_neg()?,
            offset: rhs.offset.checked_neg()?,
            ..rhs
        })
    }

    fn mul(self, rhs: Self) -> Option<Self> {
        match (self.scale, rhs.scale) {
            (0, _) => Some(Self {
                iv: rhs.iv,
                scale: rhs.scale.checked_mul(self.offset)?,
                offset: rhs.offset.checked_mul(self.offset)?,
            }),
            (_, 0) => Some(Self {
                iv: self.iv,
                scale: self.scale.checked_mul(rhs.offset)?,
                offset: self.offset.checked_mul(rhs.offset)?,
            }),
            _ => None,
        }
    }
}

fn lower_initial_value(
    function: &mut Function,
    preheader: usize,
    init: Operand,
    affine: Affine,
    next_reg: &mut u32,
) -> Option<Operand> {
    match init {
        Operand::Imm(value) => Some(Operand::Imm(
            value
                .checked_mul(affine.scale)?
                .checked_add(affine.offset)?,
        )),
        Operand::Reg(reg) => {
            let scaled = if affine.scale == 1 {
                reg
            } else {
                let dst = VirtualReg(*next_reg);
                *next_reg += 1;
                function.blocks[preheader]
                    .insts
                    .push(scale_inst(dst, reg, affine.scale));
                dst
            };
            if affine.offset == 0 {
                Some(Operand::Reg(scaled))
            } else {
                let dst = VirtualReg(*next_reg);
                *next_reg += 1;
                function.blocks[preheader]
                    .insts
                    .push(add_const_inst(dst, scaled, affine.offset));
                Some(Operand::Reg(dst))
            }
        }
    }
}

fn insert_header_phis(function: &mut Function, header: usize, new_phis: Vec<Inst>) {
    let block = &mut function.blocks[header];
    let first_non_phi = block
        .insts
        .iter()
        .position(|inst| !matches!(inst, Inst::Phi { .. }))
        .unwrap_or(block.insts.len());
    block.insts.splice(first_non_phi..first_non_phi, new_phis);
}

fn replace_loop_uses(
    function: &mut Function,
    loop_info: &LoopInfo,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) {
    for block in &loop_info.blocks {
        for inst in &mut function.blocks[block.0].insts {
            replace_inst_uses(inst, replacements);
        }
        if let Some(terminator) = &mut function.blocks[block.0].terminator {
            replace_terminator_uses(terminator, replacements);
        }
    }
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for value in incoming.values_mut() {
                replace_operand(value, replacements);
            }
        }
        Inst::Move { src, .. } => replace_reg(src, replacements),
        Inst::Load {
            src: LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } | Inst::AddrOf { .. } => {}
        Inst::Store { dst, src } => {
            replace_store_dest(dst, replacements);
            replace_operand(src, replacements);
        }
        Inst::Zero { dst, .. } => replace_address(dst, replacements),
        Inst::Binary { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
        }
        Inst::Call { args, .. } => {
            for arg in args {
                replace_operand(arg, replacements);
            }
        }
    }
}

fn replace_terminator_uses(
    terminator: &mut Terminator,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) {
    match terminator {
        Terminator::Branch { cond, .. } => replace_branch_cond(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_branch_cond(cond: &mut BranchCond, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match cond {
        BranchCond::Truthy(cond) => replace_operand(cond, replacements),
        BranchCond::Compare { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
        }
    }
}

fn replace_store_dest(dst: &mut StoreDest, replacements: &HashMap<VirtualReg, VirtualReg>) {
    replace_address(dst, replacements);
}

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Address::Mem(Mem { base, .. }) = address {
        replace_reg(base, replacements);
    }
}

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Operand::Reg(reg) = operand {
        replace_reg(reg, replacements);
    }
}

fn replace_reg(reg: &mut VirtualReg, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Some(replacement) = replacements.get(reg) {
        *reg = *replacement;
    }
}

fn loop_def_insts(function: &Function, loop_info: &LoopInfo) -> HashMap<VirtualReg, Inst> {
    loop_info
        .blocks
        .iter()
        .flat_map(|block| function.blocks[block.0].insts.iter())
        .filter_map(|inst| inst_dst(inst).map(|dst| (dst, inst.clone())))
        .collect()
}

fn find_def<'a>(function: &'a Function, loop_info: &LoopInfo, reg: VirtualReg) -> Option<&'a Inst> {
    loop_info
        .blocks
        .iter()
        .flat_map(|block| function.blocks[block.0].insts.iter())
        .find(|inst| inst_dst(inst) == Some(reg))
}

fn has_loop_use(function: &Function, loop_info: &LoopInfo, reg: VirtualReg) -> bool {
    loop_info.blocks.iter().any(|block| {
        function.blocks[block.0]
            .insts
            .iter()
            .any(|inst| inst.uses().contains(&reg))
            || function.blocks[block.0]
                .terminator
                .as_ref()
                .is_some_and(|terminator| terminator.uses().contains(&reg))
    })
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

fn scale_inst(dst: VirtualReg, base: VirtualReg, scale: i32) -> Inst {
    Inst::Binary {
        op: BinaryOp::Mul,
        dst,
        lhs: Operand::Reg(base),
        rhs: Operand::Imm(scale),
    }
}

fn add_const_inst(dst: VirtualReg, base: VirtualReg, offset: i32) -> Inst {
    Inst::Binary {
        op: BinaryOp::Add,
        dst,
        lhs: Operand::Reg(base),
        rhs: Operand::Imm(offset),
    }
}
