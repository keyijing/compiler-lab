use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::error::IrError;
use crate::ir::{Function, Inst, Operand, VirtualReg};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstPosition {
    pub block: usize,
    pub inst: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Liveness {
    block_live_in: Vec<HashSet<VirtualReg>>,
    block_live_out: Vec<HashSet<VirtualReg>>,
    live_before: HashMap<InstPosition, HashSet<VirtualReg>>,
    live_after: HashMap<InstPosition, HashSet<VirtualReg>>,
}

impl Liveness {
    pub fn block_live_in(&self, block_index: usize) -> Option<&HashSet<VirtualReg>> {
        self.block_live_in.get(block_index)
    }

    pub fn block_live_out(&self, block_index: usize) -> Option<&HashSet<VirtualReg>> {
        self.block_live_out.get(block_index)
    }

    pub fn live_before(&self, position: InstPosition) -> Option<&HashSet<VirtualReg>> {
        self.live_before.get(&position)
    }

    pub fn live_after(&self, position: InstPosition) -> Option<&HashSet<VirtualReg>> {
        self.live_after.get(&position)
    }
}

#[derive(Clone, Debug, Default)]
struct BlockTransfer {
    use_set: HashSet<VirtualReg>,
    def_set: HashSet<VirtualReg>,
}

pub fn analyze_liveness(function: &Function) -> Result<Liveness, IrError> {
    let labels = function.block_labels();
    let transfers = block_transfers(function);
    let (block_live_in, block_live_out) = solve_block_liveness(function, &labels, &transfers)?;
    let (live_before, live_after) = inst_liveness(function, &block_live_out);

    Ok(Liveness {
        block_live_in,
        block_live_out,
        live_before,
        live_after,
    })
}

pub fn analyze_required_insts(function: &Function) -> HashSet<InstPosition> {
    let mut defs = HashMap::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let position = InstPosition {
                block: block_index,
                inst: inst_index,
            };
            for reg in inst.defs() {
                defs.insert(reg, position);
            }
        }
    }

    let mut required = HashSet::new();
    let mut used_regs = VecDeque::new();

    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            if !inst_must_be_kept(inst) {
                continue;
            }
            mark_inst_required(
                InstPosition {
                    block: block_index,
                    inst: inst_index,
                },
                inst,
                &mut required,
                &mut used_regs,
            );
        }
        if let Some(terminator) = &block.terminator {
            used_regs.extend(terminator.uses());
        }
    }

    while let Some(reg) = used_regs.pop_front() {
        let Some(position) = defs.get(&reg).copied() else {
            continue;
        };
        let inst = &function.blocks[position.block].insts[position.inst];
        mark_inst_required(position, inst, &mut required, &mut used_regs);
    }

    required
}

fn mark_inst_required(
    position: InstPosition,
    inst: &Inst,
    required: &mut HashSet<InstPosition>,
    used_regs: &mut VecDeque<VirtualReg>,
) {
    if required.insert(position) {
        used_regs.extend(inst.uses());
    }
}

fn inst_must_be_kept(inst: &Inst) -> bool {
    matches!(
        inst,
        Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. }
    )
}

fn block_transfers(function: &Function) -> Vec<BlockTransfer> {
    let mut transfers = vec![BlockTransfer::default(); function.blocks.len()];

    for (block_index, block) in function.blocks.iter().enumerate() {
        for inst in &block.insts {
            if !matches!(inst, Inst::Phi { .. }) {
                for reg in inst.uses() {
                    if !transfers[block_index].def_set.contains(&reg) {
                        transfers[block_index].use_set.insert(reg);
                    }
                }
            }
            for reg in inst.defs() {
                transfers[block_index].def_set.insert(reg);
            }
        }
        if let Some(terminator) = &block.terminator {
            for reg in terminator.uses() {
                if !transfers[block_index].def_set.contains(&reg) {
                    transfers[block_index].use_set.insert(reg);
                }
            }
        }
    }

    transfers
}

fn solve_block_liveness(
    function: &Function,
    labels: &HashMap<&str, usize>,
    transfers: &[BlockTransfer],
) -> Result<(Vec<HashSet<VirtualReg>>, Vec<HashSet<VirtualReg>>), IrError> {
    let mut live_in = vec![HashSet::new(); function.blocks.len()];
    let mut live_out = vec![HashSet::new(); function.blocks.len()];

    loop {
        let mut changed = false;
        for (block_index, block) in function.blocks.iter().enumerate().rev() {
            let mut out = HashSet::new();
            for successor in block.successor_labels() {
                let Some(successor_index) = labels.get(successor).copied() else {
                    return Err(IrError::lowering(
                        format!("unknown successor block `{successor}`"),
                        None,
                    ));
                };
                out.extend(live_in[successor_index].iter().copied());
                out.extend(phi_edge_uses(
                    &function.blocks[successor_index].insts,
                    &block.label,
                ));
            }

            let mut input = transfers[block_index].use_set.clone();
            input.extend(
                out.difference(&transfers[block_index].def_set)
                    .copied()
                    .collect::<Vec<_>>(),
            );

            if live_out[block_index] != out {
                live_out[block_index] = out;
                changed = true;
            }
            if live_in[block_index] != input {
                live_in[block_index] = input;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    Ok((live_in, live_out))
}

fn phi_edge_uses(successor_insts: &[Inst], predecessor_label: &str) -> Vec<VirtualReg> {
    let mut uses = Vec::new();

    for inst in successor_insts {
        let Inst::Phi { incoming, .. } = inst else {
            continue;
        };
        uses.extend(incoming.iter().filter_map(|incoming| {
            if incoming.pred == predecessor_label {
                match &incoming.value {
                    Operand::Reg(reg) => Some(*reg),
                    Operand::Imm(_) => None,
                }
            } else {
                None
            }
        }));
    }

    uses
}

fn inst_liveness(
    function: &Function,
    block_live_out: &[HashSet<VirtualReg>],
) -> (
    HashMap<InstPosition, HashSet<VirtualReg>>,
    HashMap<InstPosition, HashSet<VirtualReg>>,
) {
    let mut live_before = HashMap::new();
    let mut live_after = HashMap::new();

    for (block_index, block) in function.blocks.iter().enumerate() {
        let mut live = block_live_out[block_index].clone();
        if let Some(terminator) = &block.terminator {
            for reg in terminator.uses() {
                live.insert(reg);
            }
        }
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let position = InstPosition {
                block: block_index,
                inst: inst_index,
            };
            live_after.insert(position, live.clone());
            for reg in inst.defs() {
                live.remove(&reg);
            }
            if !matches!(inst, Inst::Phi { .. }) {
                for reg in inst.uses() {
                    live.insert(reg);
                }
            }
            live_before.insert(position, live.clone());
        }
    }

    (live_before, live_after)
}
