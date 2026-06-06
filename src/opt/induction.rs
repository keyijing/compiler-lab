use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, BranchCond, Function, Inst, LoadSource, Mem, Operand, PhiIncoming, Program,
    StoreDest, Terminator, VirtualReg, build_cfg,
};
use crate::opt::loops::{
    LoopAnalysis, LoopInfo, LoopValueFacts, has_direct_preheader_jump, loop_def_insts,
};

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
    latches: Vec<InductionLatch>,
}

#[derive(Clone, Debug)]
struct InductionLatch {
    block: usize,
    update_reg: VirtualReg,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Affine {
    iv: VirtualReg,
    scale: InvariantExpr,
    offset: InvariantExpr,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct InvariantExpr {
    constant: i32,
    terms: Vec<InvariantTerm>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InvariantTerm {
    reg: VirtualReg,
    scale: i32,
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
    if predecessors.len() < 2 {
        return false;
    }

    let inductions = basic_inductions(function, loop_info, predecessors);
    if inductions.is_empty() {
        return false;
    }

    let value_facts = LoopValueFacts::new(function, loop_info);
    let def_insts = loop_def_insts(function, loop_info);
    let update_regs = inductions
        .iter()
        .flat_map(|induction| induction.latches.iter().map(|latch| latch.update_reg))
        .collect::<HashSet<_>>();
    let candidates = candidates(
        function,
        loop_info,
        &inductions,
        &def_insts,
        &value_facts,
        &update_regs,
    );
    if candidates.is_empty() {
        return false;
    }

    let mut replacements = HashMap::new();
    let mut header_phis = Vec::new();
    let mut latch_updates = HashMap::<usize, Vec<Inst>>::new();
    let preheader_label = function.blocks[loop_info.preheader.0].label.clone();

    for candidate in candidates {
        let Some(delta) = candidate.affine.scale.scale(candidate.induction.step) else {
            continue;
        };

        let reduced = VirtualReg(*next_reg);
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
        let Some(delta) = lower_invariant_offset(
            function,
            loop_info.preheader.0,
            Operand::Imm(0),
            &delta,
            next_reg,
        ) else {
            continue;
        };
        let mut incoming = PhiIncoming::from([(preheader_label.clone(), init)]);
        for latch in &candidate.induction.latches {
            let reduced_next = VirtualReg(*next_reg);
            *next_reg += 1;
            let latch_label = function.blocks[latch.block].label.clone();
            incoming.insert(latch_label, Operand::Reg(reduced_next));
            latch_updates
                .entry(latch.block)
                .or_default()
                .push(add_operand_inst(reduced_next, reduced, delta.clone()));
        }
        header_phis.push(Inst::Phi {
            dst: reduced,
            incoming,
        });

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
    if loop_predecessors.is_empty() {
        return Vec::new();
    }
    if loop_predecessors.iter().any(|latch| {
        !matches!(
            function.blocks[latch.0].terminator,
            Some(Terminator::Jump { ref target })
                if target == &function.blocks[loop_info.header.0].label
        )
    }) {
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
            let mut step = None;
            let mut latches = Vec::new();
            for latch in &loop_predecessors {
                let latch_value = incoming.get(&function.blocks[latch.0].label)?;
                let Operand::Reg(update_reg) = latch_value else {
                    return None;
                };
                let update = find_def(function, loop_info, *update_reg)?;
                let latch_step = induction_step(update, *dst)?;
                if step.is_some_and(|step| step != latch_step) {
                    return None;
                }
                step = Some(latch_step);
                latches.push(InductionLatch {
                    block: latch.0,
                    update_reg: *update_reg,
                });
            }
            let step = step?;
            if step == 0 {
                return None;
            }
            Some(BasicInduction {
                reg: *dst,
                init,
                step,
                latches,
            })
        })
        .collect()
}

fn candidates(
    function: &Function,
    loop_info: &LoopInfo,
    inductions: &[BasicInduction],
    def_insts: &HashMap<VirtualReg, Inst>,
    value_facts: &LoopValueFacts,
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
                let Some(affine) =
                    inst_affine(inst, induction.reg, def_insts, value_facts, &mut visiting)
                else {
                    continue;
                };
                if affine.scale.is_zero() || (affine.scale.is_one() && affine.offset.is_zero()) {
                    continue;
                }
                if seen.insert((dst, affine.clone())) {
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
    value_facts: &LoopValueFacts,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    match inst {
        Inst::Binary { op, lhs, rhs, .. } => {
            let lhs = operand_affine(lhs, iv, def_insts, value_facts, visiting)?;
            let rhs = operand_affine(rhs, iv, def_insts, value_facts, visiting)?;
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
        Inst::Move { src, .. } => reg_affine(*src, iv, def_insts, value_facts, visiting),
        Inst::Load {
            src: LoadSource::Imm(value),
            ..
        } => Some(Affine {
            iv,
            scale: InvariantExpr::zero(),
            offset: InvariantExpr::constant(*value),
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
    value_facts: &LoopValueFacts,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    match operand {
        Operand::Imm(value) => Some(Affine {
            iv,
            scale: InvariantExpr::zero(),
            offset: InvariantExpr::constant(*value),
        }),
        Operand::Reg(reg) => reg_affine(*reg, iv, def_insts, value_facts, visiting),
    }
}

fn reg_affine(
    reg: VirtualReg,
    iv: VirtualReg,
    def_insts: &HashMap<VirtualReg, Inst>,
    value_facts: &LoopValueFacts,
    visiting: &mut HashSet<VirtualReg>,
) -> Option<Affine> {
    if reg == iv {
        return Some(Affine {
            iv,
            scale: InvariantExpr::constant(1),
            offset: InvariantExpr::zero(),
        });
    }
    if value_facts.is_invariant_reg(reg) {
        return Some(Affine {
            iv,
            scale: InvariantExpr::zero(),
            offset: InvariantExpr::reg(reg),
        });
    }
    if !visiting.insert(reg) {
        return None;
    }
    let affine = def_insts
        .get(&reg)
        .and_then(|inst| inst_affine(inst, iv, def_insts, value_facts, visiting));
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
            scale: self.scale.add(&rhs.scale)?,
            offset: self.offset.add(&rhs.offset)?,
        })
    }

    fn sub(self, rhs: Self) -> Option<Self> {
        self.add(Self {
            scale: rhs.scale.scale(-1)?,
            offset: rhs.offset.scale(-1)?,
            ..rhs
        })
    }

    fn mul(self, rhs: Self) -> Option<Self> {
        if self.iv != rhs.iv {
            return None;
        }
        if self.is_invariant() {
            rhs.scale_by_expr(&self.offset)
        } else if rhs.is_invariant() {
            self.scale_by_expr(&rhs.offset)
        } else {
            None
        }
    }

    fn is_invariant(&self) -> bool {
        self.scale.is_zero()
    }

    fn scale_by_expr(self, value: &InvariantExpr) -> Option<Self> {
        Some(Self {
            iv: self.iv,
            scale: self.scale.mul(value)?,
            offset: self.offset.mul(value)?,
        })
    }
}

impl InvariantExpr {
    fn zero() -> Self {
        Self::default()
    }

    fn constant(value: i32) -> Self {
        Self {
            constant: value,
            terms: Vec::new(),
        }
    }

    fn reg(reg: VirtualReg) -> Self {
        Self {
            constant: 0,
            terms: vec![InvariantTerm { reg, scale: 1 }],
        }
    }

    fn is_zero(&self) -> bool {
        self.constant == 0 && self.terms.is_empty()
    }

    fn is_one(&self) -> bool {
        self.constant == 1 && self.terms.is_empty()
    }

    fn constant_value(&self) -> Option<i32> {
        self.terms.is_empty().then_some(self.constant)
    }

    fn add(&self, rhs: &Self) -> Option<Self> {
        let mut result = Self {
            constant: self.constant.checked_add(rhs.constant)?,
            terms: self.terms.clone(),
        };
        result.terms.extend(rhs.terms.iter().copied());
        result.normalize()
    }

    fn scale(&self, scale: i32) -> Option<Self> {
        if scale == 0 {
            return Some(Self::zero());
        }
        let result = Self {
            constant: self.constant.checked_mul(scale)?,
            terms: self
                .terms
                .iter()
                .map(|term| {
                    Some(InvariantTerm {
                        reg: term.reg,
                        scale: term.scale.checked_mul(scale)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        };
        result.normalize()
    }

    fn mul(&self, rhs: &Self) -> Option<Self> {
        if let Some(value) = self.constant_value() {
            rhs.scale(value)
        } else if let Some(value) = rhs.constant_value() {
            self.scale(value)
        } else {
            None
        }
    }

    fn normalize(mut self) -> Option<Self> {
        self.terms.sort_by_key(|term| term.reg.index());
        let mut terms: Vec<InvariantTerm> = Vec::new();
        for term in self.terms {
            if term.scale == 0 {
                continue;
            }
            if let Some(last) = terms.last_mut() {
                if last.reg == term.reg {
                    last.scale = last.scale.checked_add(term.scale)?;
                    if last.scale == 0 {
                        terms.pop();
                    }
                    continue;
                }
            }
            terms.push(term);
        }
        self.terms = terms;
        Some(self)
    }
}

fn lower_initial_value(
    function: &mut Function,
    preheader: usize,
    init: Operand,
    affine: Affine,
    next_reg: &mut u32,
) -> Option<Operand> {
    let init = scale_initial_operand(function, preheader, init, &affine.scale, next_reg)?;
    lower_invariant_offset(function, preheader, init, &affine.offset, next_reg)
}

fn scale_initial_operand(
    function: &mut Function,
    preheader: usize,
    init: Operand,
    scale: &InvariantExpr,
    next_reg: &mut u32,
) -> Option<Operand> {
    if let Some(scale) = scale.constant_value() {
        return match init {
            Operand::Imm(value) => Some(Operand::Imm(value.checked_mul(scale)?)),
            Operand::Reg(reg) if scale == 1 => Some(Operand::Reg(reg)),
            Operand::Reg(reg) => {
                let dst = VirtualReg(*next_reg);
                *next_reg += 1;
                function.blocks[preheader]
                    .insts
                    .push(scale_inst(dst, reg, scale));
                Some(Operand::Reg(dst))
            }
        };
    }

    match init {
        Operand::Imm(0) => Some(Operand::Imm(0)),
        Operand::Imm(value) => {
            let scaled = scale.scale(value)?;
            lower_invariant_offset(function, preheader, Operand::Imm(0), &scaled, next_reg)
        }
        Operand::Reg(reg) => {
            let scale =
                lower_invariant_offset(function, preheader, Operand::Imm(0), scale, next_reg)?;
            let Operand::Reg(scale) = scale else {
                return Some(Operand::Imm(0));
            };
            let dst = VirtualReg(*next_reg);
            *next_reg += 1;
            function.blocks[preheader].insts.push(Inst::Binary {
                op: BinaryOp::Mul,
                dst,
                lhs: Operand::Reg(reg),
                rhs: Operand::Reg(scale),
            });
            Some(Operand::Reg(dst))
        }
    }
}

fn lower_invariant_offset(
    function: &mut Function,
    preheader: usize,
    base: Operand,
    offset: &InvariantExpr,
    next_reg: &mut u32,
) -> Option<Operand> {
    let mut value = match base {
        Operand::Imm(value) => Operand::Imm(value.checked_add(offset.constant)?),
        Operand::Reg(reg) if offset.constant == 0 => Operand::Reg(reg),
        Operand::Reg(reg) => {
            let dst = VirtualReg(*next_reg);
            *next_reg += 1;
            function.blocks[preheader]
                .insts
                .push(add_const_inst(dst, reg, offset.constant));
            Operand::Reg(dst)
        }
    };

    for term in &offset.terms {
        let term = lower_invariant_term(function, preheader, *term, next_reg);
        value = add_operand(function, preheader, value, term, next_reg)?;
    }

    Some(value)
}

fn lower_invariant_term(
    function: &mut Function,
    preheader: usize,
    term: InvariantTerm,
    next_reg: &mut u32,
) -> Operand {
    if term.scale == 1 {
        return Operand::Reg(term.reg);
    }

    let dst = VirtualReg(*next_reg);
    *next_reg += 1;
    function.blocks[preheader]
        .insts
        .push(scale_inst(dst, term.reg, term.scale));
    Operand::Reg(dst)
}

fn add_operand(
    function: &mut Function,
    preheader: usize,
    lhs: Operand,
    rhs: Operand,
    next_reg: &mut u32,
) -> Option<Operand> {
    match (lhs, rhs) {
        (Operand::Imm(lhs), Operand::Imm(rhs)) => Some(Operand::Imm(lhs.checked_add(rhs)?)),
        (Operand::Imm(0), operand) | (operand, Operand::Imm(0)) => Some(operand),
        (Operand::Reg(reg), Operand::Imm(value)) | (Operand::Imm(value), Operand::Reg(reg)) => {
            let dst = VirtualReg(*next_reg);
            *next_reg += 1;
            function.blocks[preheader]
                .insts
                .push(add_const_inst(dst, reg, value));
            Some(Operand::Reg(dst))
        }
        (Operand::Reg(lhs), Operand::Reg(rhs)) => {
            let dst = VirtualReg(*next_reg);
            *next_reg += 1;
            function.blocks[preheader].insts.push(Inst::Binary {
                op: BinaryOp::Add,
                dst,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            });
            Some(Operand::Reg(dst))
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

fn add_operand_inst(dst: VirtualReg, base: VirtualReg, offset: Operand) -> Inst {
    Inst::Binary {
        op: BinaryOp::Add,
        dst,
        lhs: Operand::Reg(base),
        rhs: offset,
    }
}
