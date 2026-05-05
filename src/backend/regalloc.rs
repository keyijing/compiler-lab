use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::ir::{Function, Inst, Operand, Program, VirtualReg};

const ALLOCATABLE_REGS: [Reg; 12] = [
    Reg::S0,
    Reg::S1,
    Reg::S2,
    Reg::S3,
    Reg::S4,
    Reg::S5,
    Reg::S6,
    Reg::S7,
    Reg::S8,
    Reg::S9,
    Reg::S10,
    Reg::S11,
];

#[derive(Clone, Debug, Default)]
pub struct AllocatedProgram {
    pub functions: HashMap<String, FunctionAllocation>,
}

#[derive(Clone, Debug, Default)]
pub struct FunctionAllocation {
    pub locations: HashMap<VirtualReg, RegLocation>,
    pub used_callee_saved: Vec<Reg>,
}

impl FunctionAllocation {
    pub fn location(&self, reg: VirtualReg) -> Result<RegLocation, BackendError> {
        self.locations
            .get(&reg)
            .copied()
            .ok_or_else(|| BackendError::lowering(format!("missing allocation for `{reg}`")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegLocation {
    Phys(Reg),
    Spill,
}

pub fn allocate_program(program: &Program) -> Result<AllocatedProgram, BackendError> {
    let mut functions = HashMap::new();
    for function in &program.functions {
        functions.insert(function.label.clone(), allocate_function(function)?);
    }
    Ok(AllocatedProgram { functions })
}

fn allocate_function(function: &Function) -> Result<FunctionAllocation, BackendError> {
    let liveness = analyze_liveness(function)?;
    let graph = build_interference(function, &liveness);
    let mut regs = function.virtual_regs().into_iter().collect::<Vec<_>>();
    regs.sort_by(|lhs, rhs| {
        graph
            .degree(*rhs)
            .cmp(&graph.degree(*lhs))
            .then_with(|| lhs.index().cmp(&rhs.index()))
    });

    let mut locations = HashMap::new();
    for reg in regs {
        let neighbor_phys = graph
            .edges
            .get(&reg)
            .into_iter()
            .flat_map(|neighbors| neighbors.iter())
            .filter_map(|neighbor| match locations.get(neighbor) {
                Some(RegLocation::Phys(reg)) => Some(*reg),
                _ => None,
            })
            .collect::<HashSet<_>>();
        let location = ALLOCATABLE_REGS
            .into_iter()
            .find(|candidate| !neighbor_phys.contains(candidate))
            .map_or(RegLocation::Spill, RegLocation::Phys);
        locations.insert(reg, location);
    }

    let mut used_callee_saved = locations
        .values()
        .filter_map(|location| match location {
            RegLocation::Phys(reg) => Some(*reg),
            RegLocation::Spill => None,
        })
        .collect::<Vec<_>>();
    used_callee_saved.sort();
    used_callee_saved.dedup();

    Ok(FunctionAllocation {
        locations,
        used_callee_saved,
    })
}

#[derive(Clone, Debug)]
struct Liveness {
    live_before: HashMap<(usize, usize), HashSet<VirtualReg>>,
    live_after: HashMap<(usize, usize), HashSet<VirtualReg>>,
}

fn analyze_liveness(function: &Function) -> Result<Liveness, BackendError> {
    let labels = function.block_labels();
    let mut block_use = vec![HashSet::new(); function.blocks.len()];
    let mut block_def = vec![HashSet::new(); function.blocks.len()];

    for (block_index, block) in function.blocks.iter().enumerate() {
        for inst in &block.insts {
            if !matches!(inst, Inst::Phi { .. }) {
                for reg in inst.uses() {
                    if !block_def[block_index].contains(&reg) {
                        block_use[block_index].insert(reg);
                    }
                }
            }
            for reg in inst.defs() {
                block_def[block_index].insert(reg);
            }
        }
    }

    let mut live_in = vec![HashSet::new(); function.blocks.len()];
    let mut live_out = vec![HashSet::new(); function.blocks.len()];

    loop {
        let mut changed = false;
        for (block_index, block) in function.blocks.iter().enumerate().rev() {
            let mut out = HashSet::new();
            for successor in block.successor_labels() {
                let Some(successor_index) = labels.get(successor).copied() else {
                    return Err(BackendError::lowering(format!(
                        "unknown successor block `{successor}`"
                    )));
                };
                out.extend(live_in[successor_index].iter().copied());
                for inst in &function.blocks[successor_index].insts {
                    let Inst::Phi { incoming, .. } = inst else {
                        continue;
                    };
                    out.extend(incoming.iter().filter_map(|incoming| {
                        if incoming.pred == block.label {
                            match &incoming.value {
                                Operand::Reg(reg) => Some(*reg),
                                Operand::Imm(_) => None,
                            }
                        } else {
                            None
                        }
                    }));
                }
            }

            let mut input = block_use[block_index].clone();
            input.extend(
                out.difference(&block_def[block_index])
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

    let mut live_before = HashMap::new();
    let mut live_after = HashMap::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        let mut live = live_out[block_index].clone();
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            live_after.insert((block_index, inst_index), live.clone());
            for reg in inst.defs() {
                live.remove(&reg);
            }
            if !matches!(inst, Inst::Phi { .. }) {
                for reg in inst.uses() {
                    live.insert(reg);
                }
            }
            live_before.insert((block_index, inst_index), live.clone());
        }
    }

    Ok(Liveness {
        live_before,
        live_after,
    })
}

fn build_interference(function: &Function, liveness: &Liveness) -> InterferenceGraph {
    let mut graph = InterferenceGraph::default();
    for reg in function.virtual_regs() {
        graph.edges.entry(reg).or_default();
    }
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            if let Some(live_before) = liveness.live_before.get(&(block_index, inst_index)) {
                add_live_set_interference(live_before, &mut graph);
            }
            let live_after = liveness
                .live_after
                .get(&(block_index, inst_index))
                .cloned()
                .unwrap_or_default();
            add_live_set_interference(&live_after, &mut graph);
            for def in inst.defs() {
                for live in &live_after {
                    if def != *live {
                        graph.add_edge(def, *live);
                    }
                }
            }
        }
    }
    graph
}

fn add_live_set_interference(live: &HashSet<VirtualReg>, graph: &mut InterferenceGraph) {
    let regs = live.iter().copied().collect::<Vec<_>>();
    for (index, lhs) in regs.iter().copied().enumerate() {
        for rhs in regs.iter().copied().skip(index + 1) {
            graph.add_edge(lhs, rhs);
        }
    }
}

#[derive(Default)]
struct InterferenceGraph {
    edges: HashMap<VirtualReg, HashSet<VirtualReg>>,
}

impl InterferenceGraph {
    fn add_edge(&mut self, lhs: VirtualReg, rhs: VirtualReg) {
        self.edges.entry(lhs).or_default().insert(rhs);
        self.edges.entry(rhs).or_default().insert(lhs);
    }

    fn degree(&self, reg: VirtualReg) -> usize {
        self.edges.get(&reg).map_or(0, HashSet::len)
    }
}
