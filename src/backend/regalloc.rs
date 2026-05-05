use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::ir::{
    Address, Function, Inst, InstPosition, Liveness, Operand, Program, VirtualReg, analyze_liveness,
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

const SCRATCH_REGS: [Reg; 3] = [Reg::T0, Reg::T1, Reg::T2];

const CALLER_SAVED_REGS: [Reg; 15] = [
    Reg::A0,
    Reg::A1,
    Reg::A2,
    Reg::A3,
    Reg::A4,
    Reg::A5,
    Reg::A6,
    Reg::A7,
    Reg::T0,
    Reg::T1,
    Reg::T2,
    Reg::T3,
    Reg::T4,
    Reg::T5,
    Reg::T6,
];

const ALLOCATABLE_REGS: [Reg; 27] = [
    Reg::A0,
    Reg::A1,
    Reg::A2,
    Reg::A3,
    Reg::A4,
    Reg::A5,
    Reg::A6,
    Reg::A7,
    Reg::T0,
    Reg::T1,
    Reg::T2,
    Reg::T3,
    Reg::T4,
    Reg::T5,
    Reg::T6,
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
    let liveness =
        analyze_liveness(function).map_err(|error| BackendError::lowering(error.to_string()))?;
    let graph = build_interference(function, &liveness);
    let mut regs = function.virtual_regs().into_iter().collect::<Vec<_>>();
    regs.sort_by(|lhs, rhs| {
        graph
            .degree(InterferenceNode::Virtual(*rhs))
            .cmp(&graph.degree(InterferenceNode::Virtual(*lhs)))
            .then_with(|| lhs.index().cmp(&rhs.index()))
    });

    let mut locations = HashMap::new();
    for reg in regs {
        let neighbor_phys = graph
            .edges
            .get(&InterferenceNode::Virtual(reg))
            .into_iter()
            .flat_map(|neighbors| neighbors.iter())
            .filter_map(|neighbor| match neighbor {
                InterferenceNode::Phys(reg) => Some(*reg),
                InterferenceNode::Virtual(neighbor) => match locations.get(neighbor) {
                    Some(RegLocation::Phys(reg)) => Some(*reg),
                    _ => None,
                },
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
            RegLocation::Phys(reg) if is_callee_saved(*reg) => Some(*reg),
            RegLocation::Phys(_) => None,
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

fn build_interference(function: &Function, liveness: &Liveness) -> InterferenceGraph {
    let mut graph = InterferenceGraph::default();
    for reg in ALLOCATABLE_REGS {
        graph.add_node(InterferenceNode::Phys(reg));
    }
    for reg in function.virtual_regs() {
        graph.add_node(InterferenceNode::Virtual(reg));
    }
    add_param_interference(function, &mut graph);
    add_phi_copy_interference(function, &mut graph);

    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let position = InstPosition {
                block: block_index,
                inst: inst_index,
            };
            if let Some(live_before) = liveness.live_before(position) {
                add_live_set_interference(live_before, &mut graph);
            }
            let live_after = liveness.live_after(position).cloned().unwrap_or_default();
            add_live_set_interference(&live_after, &mut graph);
            for def in inst.defs() {
                for live in &live_after {
                    if def != *live {
                        graph.add_edge(
                            InterferenceNode::Virtual(def),
                            InterferenceNode::Virtual(*live),
                        );
                    }
                }
            }
            add_fixed_register_interference(inst, &live_after, &mut graph);
        }
    }
    graph
}

fn add_param_interference(function: &Function, graph: &mut InterferenceGraph) {
    let reg_param_count = function.params.len().min(ARG_REGS.len());
    for (index, param) in function
        .params
        .iter()
        .copied()
        .enumerate()
        .take(reg_param_count)
    {
        for (arg_index, arg_reg) in ARG_REGS.iter().copied().enumerate().take(reg_param_count) {
            if index != arg_index {
                graph.add_edge(
                    InterferenceNode::Virtual(param),
                    InterferenceNode::Phys(arg_reg),
                );
            }
        }
    }

    if function.params.len() > ARG_REGS.len() {
        for param in function.params.iter().copied() {
            for scratch in SCRATCH_REGS {
                graph.add_edge(
                    InterferenceNode::Virtual(param),
                    InterferenceNode::Phys(scratch),
                );
            }
        }
    }
}

fn add_phi_copy_interference(function: &Function, graph: &mut InterferenceGraph) {
    for block in &function.blocks {
        for inst in &block.insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };
            for scratch in SCRATCH_REGS {
                graph.add_edge(
                    InterferenceNode::Virtual(*dst),
                    InterferenceNode::Phys(scratch),
                );
            }
            for incoming in incoming {
                if let Operand::Reg(reg) = incoming.value {
                    for scratch in SCRATCH_REGS {
                        graph.add_edge(
                            InterferenceNode::Virtual(reg),
                            InterferenceNode::Phys(scratch),
                        );
                    }
                }
            }
        }
    }
}

fn add_fixed_register_interference(
    inst: &Inst,
    live_after: &HashSet<VirtualReg>,
    graph: &mut InterferenceGraph,
) {
    let defs = inst.defs().into_iter().collect::<HashSet<_>>();
    for clobbered in clobbered_regs(inst) {
        for live in live_after {
            if !defs.contains(live) {
                graph.add_edge(
                    InterferenceNode::Virtual(*live),
                    InterferenceNode::Phys(clobbered),
                );
            }
        }
    }

    match inst {
        Inst::Binary { lhs, rhs, .. } => {
            if let Operand::Reg(rhs) = rhs
                && !matches!(lhs, Operand::Reg(lhs) if lhs == rhs)
            {
                for temp in [Reg::T0, Reg::T1] {
                    graph.add_edge(
                        InterferenceNode::Virtual(*rhs),
                        InterferenceNode::Phys(temp),
                    );
                }
            }
        }
        Inst::Store {
            dst: Address::Mem(mem),
            src,
        } => {
            if !matches!(src, Operand::Reg(src) if *src == mem.base) {
                for temp in [Reg::T0, Reg::T1] {
                    graph.add_edge(
                        InterferenceNode::Virtual(mem.base),
                        InterferenceNode::Phys(temp),
                    );
                }
            }
        }
        Inst::Call { args, .. } => add_call_arg_interference(args, graph),
        _ => {}
    }
}

fn add_call_arg_interference(args: &[Operand], graph: &mut InterferenceGraph) {
    let reg_arg_count = args.len().min(ARG_REGS.len());
    for (index, arg) in args.iter().enumerate().take(reg_arg_count) {
        let Operand::Reg(arg) = arg else {
            continue;
        };
        for (arg_index, arg_reg) in ARG_REGS.iter().copied().enumerate().take(reg_arg_count) {
            if index != arg_index {
                graph.add_edge(
                    InterferenceNode::Virtual(*arg),
                    InterferenceNode::Phys(arg_reg),
                );
            }
        }
    }

    for arg in args.iter().skip(ARG_REGS.len()) {
        let Operand::Reg(arg) = arg else {
            continue;
        };
        for arg_reg in ARG_REGS {
            graph.add_edge(
                InterferenceNode::Virtual(*arg),
                InterferenceNode::Phys(arg_reg),
            );
        }
        for scratch in SCRATCH_REGS {
            graph.add_edge(
                InterferenceNode::Virtual(*arg),
                InterferenceNode::Phys(scratch),
            );
        }
    }
}

fn clobbered_regs(inst: &Inst) -> Vec<Reg> {
    match inst {
        Inst::Phi { .. } => Vec::new(),
        Inst::Load { src, .. } => {
            if source_needs_addr_scratch(src) {
                vec![Reg::T0, Reg::T1]
            } else {
                vec![Reg::T0]
            }
        }
        Inst::AddrOf { .. } => vec![Reg::T0, Reg::T1],
        Inst::Store { .. } => vec![Reg::T0, Reg::T1],
        Inst::Binary { .. } => vec![Reg::T0, Reg::T1],
        Inst::Branch { .. } => vec![Reg::T0],
        Inst::Jump { .. } => vec![Reg::T0],
        Inst::Call { .. } => CALLER_SAVED_REGS.to_vec(),
        Inst::Ret { .. } => vec![Reg::A0],
    }
}

fn source_needs_addr_scratch(source: &crate::ir::LoadSource) -> bool {
    match source {
        crate::ir::LoadSource::Imm(_) | crate::ir::LoadSource::Label(_) => false,
        crate::ir::LoadSource::Address(_) => true,
    }
}

fn add_live_set_interference(live: &HashSet<VirtualReg>, graph: &mut InterferenceGraph) {
    let regs = live.iter().copied().collect::<Vec<_>>();
    for (index, lhs) in regs.iter().copied().enumerate() {
        for rhs in regs.iter().copied().skip(index + 1) {
            graph.add_edge(
                InterferenceNode::Virtual(lhs),
                InterferenceNode::Virtual(rhs),
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum InterferenceNode {
    Virtual(VirtualReg),
    Phys(Reg),
}

#[derive(Default)]
struct InterferenceGraph {
    edges: HashMap<InterferenceNode, HashSet<InterferenceNode>>,
}

impl InterferenceGraph {
    fn add_node(&mut self, node: InterferenceNode) {
        self.edges.entry(node).or_default();
    }

    fn add_edge(&mut self, lhs: InterferenceNode, rhs: InterferenceNode) {
        if lhs == rhs {
            self.add_node(lhs);
            return;
        }
        self.edges.entry(lhs).or_default().insert(rhs);
        self.edges.entry(rhs).or_default().insert(lhs);
    }

    fn degree(&self, node: InterferenceNode) -> usize {
        self.edges.get(&node).map_or(0, HashSet::len)
    }
}

fn is_callee_saved(reg: Reg) -> bool {
    matches!(
        reg,
        Reg::S0
            | Reg::S1
            | Reg::S2
            | Reg::S3
            | Reg::S4
            | Reg::S5
            | Reg::S6
            | Reg::S7
            | Reg::S8
            | Reg::S9
            | Reg::S10
            | Reg::S11
    )
}
