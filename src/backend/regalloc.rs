use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::ir::{
    AnalysisBlock, Block, BlockPosition, DataflowAnalysis, Function, Inst, InstPosition, Operand,
    Program, VirtualReg, run_dataflow,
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

const CALLEE_SAVED_REGS: [Reg; 12] = [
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

const ALLOCATABLE_REGS: [Reg; 24] = [
    Reg::A0,
    Reg::A1,
    Reg::A2,
    Reg::A3,
    Reg::A4,
    Reg::A5,
    Reg::A6,
    Reg::A7,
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
    let liveness = analyze_liveness(function)?;
    let graph = build_interference(function, liveness);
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

    let used_callee_saved = CALLEE_SAVED_REGS
        .into_iter()
        .filter(|reg| {
            locations
                .values()
                .any(|location| *location == RegLocation::Phys(*reg))
        })
        .collect::<Vec<_>>();

    Ok(FunctionAllocation {
        locations,
        used_callee_saved,
    })
}

type LiveRegs = HashSet<VirtualReg>;

struct LivenessAfter {
    entry: LiveRegs,
    insts: HashMap<InstPosition, LiveRegs>,
}

struct LivenessAnalysis;

fn analyze_liveness(function: &Function) -> Result<LivenessAfter, BackendError> {
    run_dataflow(function, LivenessAnalysis)
        .map(|dataflow| {
            let entry = dataflow
                .blocks
                .get(&BlockPosition(0))
                .map(|block| block.input.clone())
                .unwrap_or_default();
            LivenessAfter {
                entry,
                insts: dataflow.insts,
            }
        })
        .map_err(|error| BackendError::lowering(error.to_string()))
}

impl DataflowAnalysis for LivenessAnalysis {
    type State = LiveRegs;
    type Inst = LiveRegs;

    fn successor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, AnalysisBlock<Self::State>>,
    ) -> Self::State {
        let mut state = blocks[&successor].input.clone();
        state.extend(phi_edge_uses(
            &function.blocks[successor.0].insts,
            &function.blocks[block.0].label,
        ));
        state
    }

    fn merge_successors(&self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        successors
            .into_iter()
            .fold(HashSet::new(), |mut merged, state| {
                merged.extend(state);
                merged
            })
    }

    fn analyze_block(
        &self,
        block: &Block,
        _input: Self::State,
        output: Self::State,
    ) -> (AnalysisBlock<Self::State>, Vec<Self::Inst>) {
        let mut state = output.clone();
        if let Some(terminator) = &block.terminator {
            state.extend(terminator.uses());
        }

        let mut insts = vec![LiveRegs::default(); block.insts.len()];
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let live_after = state.clone();
            for reg in inst.defs() {
                state.remove(&reg);
            }
            if !matches!(inst, Inst::Phi { .. }) {
                state.extend(inst.uses());
            }
            insts[inst_index] = live_after;
        }

        (
            AnalysisBlock {
                input: state,
                output,
            },
            insts,
        )
    }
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

fn build_interference(function: &Function, liveness: LivenessAfter) -> InterferenceGraph {
    let LivenessAfter { entry, insts } = liveness;
    let mut graph = InterferenceGraph::default();
    for reg in ALLOCATABLE_REGS {
        graph.add_node(InterferenceNode::Phys(reg));
    }
    for reg in function.virtual_regs() {
        graph.add_node(InterferenceNode::Virtual(reg));
    }
    add_param_interference(function, entry, &mut graph);

    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let position = InstPosition(block_index, inst_index);
            let live_after = insts
                .get(&position)
                .map(|live_after| live_after.clone())
                .unwrap_or_default();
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

fn add_param_interference(
    function: &Function,
    live_entry: LiveRegs,
    graph: &mut InterferenceGraph,
) {
    let params = &function.params;
    for (index, param) in params.iter().copied().enumerate() {
        for other in params.iter().copied() {
            if param != other && live_entry.contains(&other) {
                graph.add_edge(
                    InterferenceNode::Virtual(param),
                    InterferenceNode::Virtual(other),
                );
            }
        }

        for (arg_index, arg_reg) in ARG_REGS.iter().copied().enumerate().take(params.len()) {
            if index != arg_index {
                graph.add_edge(
                    InterferenceNode::Virtual(param),
                    InterferenceNode::Phys(arg_reg),
                );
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
    match inst {
        Inst::Call { args, .. } => {
            for clobbered in CALLER_SAVED_REGS {
                for live in live_after {
                    if !defs.contains(live) {
                        graph.add_edge(
                            InterferenceNode::Virtual(*live),
                            InterferenceNode::Phys(clobbered),
                        );
                    }
                }
            }
            add_call_arg_interference(args, graph);
        }
        _ => {}
    }
}

fn add_call_arg_interference(args: &[Operand], graph: &mut InterferenceGraph) {
    for (index, arg) in args.iter().enumerate() {
        let Operand::Reg(arg) = arg else {
            continue;
        };
        for (arg_index, arg_reg) in ARG_REGS.iter().copied().enumerate().take(args.len()) {
            if index != arg_index {
                graph.add_edge(
                    InterferenceNode::Virtual(*arg),
                    InterferenceNode::Phys(arg_reg),
                );
            }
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
