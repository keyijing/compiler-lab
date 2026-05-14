use std::collections::HashMap;

use crate::ir::{Address, Inst, LoadSource, Operand, Program, Terminator, VirtualReg};

pub(super) fn simplify_phis(program: &mut Program) -> bool {
    let mut changed = false;

    for function in &mut program.functions {
        let mut replacements = HashMap::new();

        for block in &mut function.blocks {
            let old_insts = std::mem::take(&mut block.insts);
            let mut new_insts = Vec::with_capacity(old_insts.len());

            for inst in old_insts {
                let Inst::Phi { dst, incoming } = &inst else {
                    new_insts.push(inst);
                    continue;
                };
                let values = incoming
                    .iter()
                    .map(|incoming| canonical_operand(incoming.value.clone(), &replacements))
                    .collect::<Vec<_>>();
                let Some(value) = common_incoming_value(&values) else {
                    new_insts.push(inst);
                    continue;
                };
                match value {
                    Operand::Reg(reg) => {
                        replacements.insert(*dst, Operand::Reg(reg));
                    }
                    Operand::Imm(value) => {
                        new_insts.push(Inst::Load {
                            dst: *dst,
                            src: LoadSource::Imm(value),
                        });
                    }
                }
                changed = true;
            }

            block.insts = new_insts;
        }

        if !replacements.is_empty() {
            for block in &mut function.blocks {
                for inst in &mut block.insts {
                    replace_inst_uses(inst, &replacements);
                }
                if let Some(terminator) = &mut block.terminator {
                    replace_terminator_uses(terminator, &replacements);
                }
            }
        }
    }

    changed
}

fn common_incoming_value(values: &[Operand]) -> Option<Operand> {
    let (first, rest) = values.split_first()?;
    rest.iter()
        .all(|value| value == first)
        .then(|| first.clone())
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, Operand>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for incoming in incoming {
                replace_operand(&mut incoming.value, replacements);
            }
        }
        Inst::Move { src, .. } => {
            let Operand::Reg(reg) = canonical_operand(Operand::Reg(*src), replacements) else {
                return;
            };
            *src = reg;
        }
        Inst::Load {
            src: LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } | Inst::AddrOf { .. } => {}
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

fn replace_terminator_uses(
    terminator: &mut Terminator,
    replacements: &HashMap<VirtualReg, Operand>,
) {
    match terminator {
        Terminator::Branch { cond, .. } => replace_operand(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, Operand>) {
    let Address::Mem(mem) = address else {
        return;
    };
    if let Operand::Reg(reg) = canonical_operand(Operand::Reg(mem.base), replacements) {
        mem.base = reg;
    }
}

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, Operand>) {
    *operand = canonical_operand(operand.clone(), replacements);
}

fn canonical_operand(mut operand: Operand, replacements: &HashMap<VirtualReg, Operand>) -> Operand {
    let mut seen = Vec::new();
    while let Operand::Reg(reg) = operand {
        if seen.contains(&reg) {
            return Operand::Reg(reg);
        }
        seen.push(reg);
        let Some(replacement) = replacements.get(&reg) else {
            return Operand::Reg(reg);
        };
        operand = replacement.clone();
    }
    operand
}
