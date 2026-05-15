use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::ir::{
    Block, BlockPosition, BlockState, DataflowAnalysis, Function, Inst, InstPosition, Operand,
    Program, Terminator, VirtualReg, analyze_dataflow,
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
    let graph = build_interference(function, &liveness);
    let spill_costs = compute_spill_costs(function);
    let move_preferences = collect_move_preferences(function);
    let mut regs = function.virtual_regs().into_iter().collect::<Vec<_>>();
    regs.sort_by(|lhs, rhs| compare_allocation_priority(*lhs, *rhs, &graph, &spill_costs));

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
        let location = candidate_registers(reg, &locations, &move_preferences)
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
    let mut analysis = LivenessAnalysis;
    analyze_dataflow(function, &mut analysis)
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
        &mut self,
        function: &Function,
        block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        let mut state = blocks[&successor].input.clone();
        let predecessor_label = &function.blocks[block.0].label;
        for inst in &function.blocks[successor.0].insts {
            let Inst::Phi { incoming, .. } = inst else {
                continue;
            };
            if let Some(Operand::Reg(reg)) = incoming.get(predecessor_label) {
                state.insert(*reg);
            }
        }
        state
    }

    fn merge_successors(&mut self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        successors
            .into_iter()
            .fold(HashSet::new(), |mut merged, state| {
                merged.extend(state);
                merged
            })
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        _input: Self::State,
        output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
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
            BlockState {
                input: state,
                output,
            },
            insts,
        )
    }
}

fn build_interference(function: &Function, liveness: &LivenessAfter) -> InterferenceGraph {
    let mut graph = InterferenceGraph::default();
    for reg in ALLOCATABLE_REGS {
        graph.add_node(InterferenceNode::Phys(reg));
    }
    for reg in function.virtual_regs() {
        graph.add_node(InterferenceNode::Virtual(reg));
    }
    add_param_interference(function, liveness.entry.clone(), &mut graph);

    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let position = InstPosition(block_index, inst_index);
            let live_after = liveness
                .insts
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
        _ => {}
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

type SpillCosts = HashMap<VirtualReg, u32>;

fn compute_spill_costs(function: &Function) -> SpillCosts {
    let block_weights = compute_block_weights(function);
    let label_to_index = function.block_labels();
    let mut costs = function
        .virtual_regs()
        .into_iter()
        .map(|reg| (reg, 1))
        .collect::<SpillCosts>();

    for param in &function.params {
        add_spill_cost(
            &mut costs,
            *param,
            block_weights.first().copied().unwrap_or(1),
        );
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_weight = block_weights[block_index];
        for inst in &block.insts {
            match inst {
                Inst::Phi { dst, incoming } => {
                    add_spill_cost(&mut costs, *dst, block_weight);
                    for (pred, value) in incoming {
                        let Operand::Reg(reg) = value else {
                            continue;
                        };
                        let weight = label_to_index
                            .get(pred.as_str())
                            .map_or(block_weight, |index| block_weights[*index]);
                        add_spill_cost(&mut costs, *reg, weight);
                    }
                }
                _ => {
                    for reg in inst.defs() {
                        add_spill_cost(&mut costs, reg, block_weight);
                    }
                    for reg in inst.uses() {
                        add_spill_cost(&mut costs, reg, block_weight);
                    }
                }
            }
        }

        if let Some(terminator) = &block.terminator {
            for reg in terminator.uses() {
                add_spill_cost(&mut costs, reg, block_weight);
            }
        }
    }

    costs
}

fn add_spill_cost(costs: &mut SpillCosts, reg: VirtualReg, weight: u32) {
    let cost = costs.entry(reg).or_insert(1);
    *cost = cost.saturating_add(weight);
}

fn compare_allocation_priority(
    lhs: VirtualReg,
    rhs: VirtualReg,
    graph: &InterferenceGraph,
    spill_costs: &SpillCosts,
) -> std::cmp::Ordering {
    let lhs_cost = u64::from(spill_costs.get(&lhs).copied().unwrap_or(1).max(1));
    let rhs_cost = u64::from(spill_costs.get(&rhs).copied().unwrap_or(1).max(1));
    let lhs_degree = graph_degree_score(graph, lhs);
    let rhs_degree = graph_degree_score(graph, rhs);
    let lhs_score = lhs_cost.saturating_mul(rhs_degree);
    let rhs_score = rhs_cost.saturating_mul(lhs_degree);

    match lhs_score.cmp(&rhs_score) {
        std::cmp::Ordering::Greater => std::cmp::Ordering::Less,
        std::cmp::Ordering::Less => std::cmp::Ordering::Greater,
        std::cmp::Ordering::Equal => graph
            .degree(InterferenceNode::Virtual(rhs))
            .cmp(&graph.degree(InterferenceNode::Virtual(lhs)))
            .then_with(|| lhs.index().cmp(&rhs.index())),
    }
}

fn graph_degree_score(graph: &InterferenceGraph, reg: VirtualReg) -> u64 {
    u64::try_from(graph.degree(InterferenceNode::Virtual(reg)))
        .unwrap_or(u64::MAX - 1)
        .saturating_add(1)
}

fn compute_block_weights(function: &Function) -> Vec<u32> {
    let mut loop_depths = vec![0_u32; function.blocks.len()];
    let labels = function.block_labels();

    for (block_index, block) in function.blocks.iter().enumerate() {
        for successor in block.successor_labels() {
            let Some(&successor_index) = labels.get(successor) else {
                continue;
            };
            if successor_index <= block_index {
                for depth in &mut loop_depths[successor_index..=block_index] {
                    *depth = depth.saturating_add(1);
                }
            }
        }
    }

    loop_depths
        .into_iter()
        .map(|depth| 10_u32.saturating_pow(depth))
        .collect()
}

type MovePreferences = HashMap<VirtualReg, HashMap<MovePreference, u32>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MovePreference {
    Virtual(VirtualReg),
    Phys(Reg),
}

fn collect_move_preferences(function: &Function) -> MovePreferences {
    let block_weights = compute_block_weights(function);
    let label_to_index = function.block_labels();
    let mut preferences = MovePreferences::new();
    let entry_weight = block_weights.first().copied().unwrap_or(1);

    for (index, param) in function.params.iter().copied().enumerate() {
        if let Some(arg_reg) = ARG_REGS.get(index).copied() {
            add_phys_preference(&mut preferences, param, arg_reg, entry_weight);
        }
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_weight = block_weights[block_index];
        for inst in &block.insts {
            match inst {
                Inst::Move { dst, src } => {
                    add_move_preference(&mut preferences, *dst, *src, block_weight);
                }
                Inst::Phi { dst, incoming } => {
                    for (pred, value) in incoming {
                        let Operand::Reg(src) = value else {
                            continue;
                        };
                        let weight = label_to_index
                            .get(pred.as_str())
                            .map_or(block_weight, |index| block_weights[*index]);
                        add_move_preference(&mut preferences, *dst, *src, weight);
                    }
                }
                Inst::Call { dst, args, .. } => {
                    for (index, arg) in args.iter().enumerate() {
                        let Some(arg_reg) = ARG_REGS.get(index).copied() else {
                            continue;
                        };
                        let Operand::Reg(reg) = arg else {
                            continue;
                        };
                        add_phys_preference(&mut preferences, *reg, arg_reg, block_weight);
                    }
                    if let Some(dst) = dst {
                        add_phys_preference(&mut preferences, *dst, Reg::A0, block_weight);
                    }
                }
                _ => {}
            }
        }

        if let Some(Terminator::Ret {
            value: Some(Operand::Reg(reg)),
        }) = &block.terminator
        {
            add_phys_preference(&mut preferences, *reg, Reg::A0, block_weight);
        }
    }

    preferences
}

fn add_move_preference(
    preferences: &mut MovePreferences,
    lhs: VirtualReg,
    rhs: VirtualReg,
    weight: u32,
) {
    if lhs == rhs {
        return;
    }
    add_preference_edge(preferences, lhs, MovePreference::Virtual(rhs), weight);
    add_preference_edge(preferences, rhs, MovePreference::Virtual(lhs), weight);
}

fn add_phys_preference(preferences: &mut MovePreferences, reg: VirtualReg, phys: Reg, weight: u32) {
    add_preference_edge(preferences, reg, MovePreference::Phys(phys), weight);
}

fn add_preference_edge(
    preferences: &mut MovePreferences,
    reg: VirtualReg,
    preference: MovePreference,
    weight: u32,
) {
    let weight_slot = preferences
        .entry(reg)
        .or_default()
        .entry(preference)
        .or_default();
    *weight_slot = weight_slot.saturating_add(weight);
}

fn candidate_registers(
    reg: VirtualReg,
    locations: &HashMap<VirtualReg, RegLocation>,
    move_preferences: &MovePreferences,
) -> Vec<Reg> {
    let mut candidates = ALLOCATABLE_REGS.to_vec();
    let preferences = move_preferences.get(&reg);
    candidates.sort_by(|lhs, rhs| {
        preference_score(*rhs, preferences, locations)
            .cmp(&preference_score(*lhs, preferences, locations))
            .then_with(|| reg_priority(*lhs).cmp(&reg_priority(*rhs)))
    });
    candidates
}

fn preference_score(
    candidate: Reg,
    preferences: Option<&HashMap<MovePreference, u32>>,
    locations: &HashMap<VirtualReg, RegLocation>,
) -> u32 {
    preferences.map_or(0, |preferences| {
        preferences
            .iter()
            .filter_map(|(preference, weight)| match preference {
                MovePreference::Phys(phys) if *phys == candidate => Some(*weight),
                MovePreference::Virtual(reg) => match locations.get(reg) {
                    Some(RegLocation::Phys(assigned)) if *assigned == candidate => Some(*weight),
                    _ => None,
                },
                _ => None,
            })
            .fold(0_u32, u32::saturating_add)
    })
}

fn reg_priority(reg: Reg) -> usize {
    ALLOCATABLE_REGS
        .iter()
        .position(|candidate| *candidate == reg)
        .unwrap_or(ALLOCATABLE_REGS.len())
}
