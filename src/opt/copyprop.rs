use std::collections::{HashMap, HashSet};

use crate::ir::{Address, BranchCond, Inst, Operand, Program, Terminator, VirtualReg};

pub(super) fn propagate_register_copies(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let copies = function
            .blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .filter_map(|inst| match inst {
                Inst::Move { dst, src } => Some((*dst, *src)),
                _ => None,
            })
            .collect::<HashMap<_, _>>();

        if copies.is_empty() {
            continue;
        }

        let replacements = copies
            .keys()
            .copied()
            .filter_map(|dst| {
                let src = copy_source(dst, &copies);
                (src != dst).then_some((dst, src))
            })
            .collect::<HashMap<_, _>>();

        if replacements.is_empty() {
            continue;
        }

        for block in &mut function.blocks {
            let old_insts = std::mem::take(&mut block.insts);
            block.insts = old_insts
                .into_iter()
                .filter_map(|mut inst| {
                    replace_inst_uses(&mut inst, &replacements);
                    if let Inst::Move { dst, .. } = inst
                        && replacements.contains_key(&dst)
                    {
                        changed = true;
                        return None;
                    }
                    Some(inst)
                })
                .collect();

            if let Some(terminator) = &mut block.terminator {
                replace_terminator_uses(terminator, &replacements);
            }
        }
    }
    changed
}

fn copy_source(reg: VirtualReg, copies: &HashMap<VirtualReg, VirtualReg>) -> VirtualReg {
    let mut reg = reg;
    let mut seen = HashSet::new();
    while let Some(src) = copies.get(&reg).copied() {
        if !seen.insert(reg) {
            break;
        }
        reg = src;
    }
    reg
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for value in incoming.values_mut() {
                replace_operand(value, replacements);
            }
        }
        Inst::Move { src, .. } => {
            if let Some(replacement) = replacements.get(src) {
                *src = *replacement;
            }
        }
        Inst::Load {
            src: crate::ir::LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } => {}
        Inst::AddrOf { .. } => {}
        Inst::Store { dst, src } => {
            replace_address(dst, replacements);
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

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Address::Mem(mem) = address
        && let Some(replacement) = replacements.get(&mem.base)
    {
        mem.base = *replacement;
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

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, VirtualReg>) {
    let Operand::Reg(reg) = operand else {
        return;
    };
    if let Some(replacement) = replacements.get(reg) {
        *operand = Operand::Reg(*replacement);
    }
}
