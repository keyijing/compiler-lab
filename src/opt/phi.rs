use crate::ir::{Inst, LoadSource, Operand, Program};

pub(super) fn simplify_phis(program: &mut Program) -> bool {
    let mut changed = false;

    for function in &mut program.functions {
        for block in &mut function.blocks {
            let old_insts = std::mem::take(&mut block.insts);
            let mut new_insts = Vec::with_capacity(old_insts.len());

            for inst in old_insts {
                let Inst::Phi { dst, incoming } = &inst else {
                    new_insts.push(inst);
                    continue;
                };
                let Some(value) = common_incoming_value(*dst, incoming.values()) else {
                    new_insts.push(inst);
                    continue;
                };
                match value {
                    Operand::Reg(reg) => {
                        new_insts.push(Inst::Move {
                            dst: *dst,
                            src: reg,
                        });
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
    }

    changed
}

fn common_incoming_value<'a>(
    dst: crate::ir::VirtualReg,
    values: impl Iterator<Item = &'a Operand>,
) -> Option<Operand> {
    let mut values = values.filter(|value| **value != Operand::Reg(dst));
    let first = values.next()?;
    values.all(|value| value == first).then(|| first.clone())
}
