use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::ir::{
    Block, BlockPosition, BlockState, DataflowAnalysis, Function, Inst, InstPosition, Object,
    Operand, Program, Terminator, VirtualReg, analyze_dataflow,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RematerializedValue {
    Imm(i32),
    Label(String),
    StackObject(Object),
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
    let pressure = compute_register_pressure(function, &liveness);
    let graph = build_interference(function, &liveness);
    let spill_costs = compute_spill_costs(function);
    let hints = collect_allocation_hints(function);
    let coalescing = coalesce_registers(function, &graph, &spill_costs, &hints, &pressure);
    let locations = color_coalesced_classes(
        function,
        &graph,
        &spill_costs,
        &hints,
        &pressure,
        &coalescing,
    );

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

pub(crate) fn collect_rematerialized_values(
    function: &Function,
) -> HashMap<VirtualReg, RematerializedValue> {
    let mut values = HashMap::new();
    for block in &function.blocks {
        for inst in &block.insts {
            match inst {
                Inst::Load {
                    dst,
                    src: crate::ir::LoadSource::Imm(value),
                } => {
                    values.insert(*dst, RematerializedValue::Imm(*value));
                }
                Inst::Load {
                    dst,
                    src: crate::ir::LoadSource::Label(label),
                } => {
                    values.insert(*dst, RematerializedValue::Label(label.clone()));
                }
                Inst::AddrOf { dst, src } => {
                    values.insert(*dst, RematerializedValue::StackObject(src.clone()));
                }
                _ => {}
            }
        }
    }
    values
}

type LiveRegs = HashSet<VirtualReg>;

struct LivenessAfter {
    entry: LiveRegs,
    insts: HashMap<InstPosition, LiveRegs>,
}

type RegisterPressure = HashMap<VirtualReg, u32>;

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

fn compute_register_pressure(function: &Function, liveness: &LivenessAfter) -> RegisterPressure {
    let block_weights = compute_block_weights(function);
    let mut pressure = RegisterPressure::default();

    add_pressure_sample(
        &mut pressure,
        &liveness.entry,
        block_weights.first().copied().unwrap_or(1),
    );

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_weight = block_weights[block_index];
        for inst_index in 0..block.insts.len() {
            let live_after = liveness
                .insts
                .get(&InstPosition(block_index, inst_index))
                .cloned()
                .unwrap_or_default();
            add_pressure_sample(&mut pressure, &live_after, block_weight);
        }
    }

    pressure
}

fn add_pressure_sample(pressure: &mut RegisterPressure, live: &LiveRegs, block_weight: u32) {
    let Some(excess) = live
        .len()
        .checked_sub(ALLOCATABLE_REGS.len())
        .map(|excess| excess.saturating_add(1))
    else {
        return;
    };
    let excess = u32::try_from(excess).unwrap_or(u32::MAX);
    let weighted_excess = block_weight.saturating_mul(excess);
    for reg in live {
        let cost = pressure.entry(*reg).or_default();
        *cost = cost.saturating_add(weighted_excess);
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

    fn virtual_neighbors(&self, reg: VirtualReg) -> impl Iterator<Item = VirtualReg> + '_ {
        self.edges
            .get(&InterferenceNode::Virtual(reg))
            .into_iter()
            .flat_map(|neighbors| neighbors.iter())
            .filter_map(|neighbor| match neighbor {
                InterferenceNode::Virtual(reg) => Some(*reg),
                InterferenceNode::Phys(_) => None,
            })
    }

    fn physical_neighbors(&self, reg: VirtualReg) -> impl Iterator<Item = Reg> + '_ {
        self.edges
            .get(&InterferenceNode::Virtual(reg))
            .into_iter()
            .flat_map(|neighbors| neighbors.iter())
            .filter_map(|neighbor| match neighbor {
                InterferenceNode::Phys(reg) => Some(*reg),
                InterferenceNode::Virtual(_) => None,
            })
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

    for reg in collect_rematerialized_values(function).keys() {
        if let Some(cost) = costs.get_mut(reg) {
            *cost = (*cost / 4).max(1);
        }
    }

    costs
}

fn add_spill_cost(costs: &mut SpillCosts, reg: VirtualReg, weight: u32) {
    let cost = costs.entry(reg).or_insert(1);
    *cost = cost.saturating_add(weight);
}

#[derive(Clone, Debug, Default)]
struct AllocationHints {
    virtual_affinities: HashMap<(VirtualReg, VirtualReg), u32>,
    physical_affinities: HashMap<VirtualReg, HashMap<Reg, u32>>,
}

impl AllocationHints {
    fn coalesce_edges(&self) -> Vec<CoalesceEdge> {
        self.virtual_affinities
            .iter()
            .map(|((lhs, rhs), weight)| CoalesceEdge {
                lhs: *lhs,
                rhs: *rhs,
                weight: *weight,
            })
            .collect()
    }

    fn add_virtual_affinity(&mut self, lhs: VirtualReg, rhs: VirtualReg, weight: u32) {
        if lhs == rhs {
            return;
        }
        let key = ordered_reg_pair(lhs, rhs);
        let weight_slot = self.virtual_affinities.entry(key).or_default();
        *weight_slot = weight_slot.saturating_add(weight);
    }

    fn add_physical_affinity(&mut self, reg: VirtualReg, phys: Reg, weight: u32) {
        let weight_slot = self
            .physical_affinities
            .entry(reg)
            .or_default()
            .entry(phys)
            .or_default();
        *weight_slot = weight_slot.saturating_add(weight);
    }

    fn physical_preferences(&self, members: &[VirtualReg]) -> HashSet<Reg> {
        members
            .iter()
            .filter_map(|member| self.physical_affinities.get(member))
            .flat_map(|preferences| preferences.keys().copied())
            .collect()
    }
}

fn collect_allocation_hints(function: &Function) -> AllocationHints {
    let block_weights = compute_block_weights(function);
    let label_to_index = function.block_labels();
    let mut hints = AllocationHints::default();
    let entry_weight = block_weights.first().copied().unwrap_or(1);

    for (index, param) in function.params.iter().copied().enumerate() {
        if let Some(arg_reg) = ARG_REGS.get(index).copied() {
            hints.add_physical_affinity(param, arg_reg, entry_weight);
        }
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_weight = block_weights[block_index];
        for inst in &block.insts {
            match inst {
                Inst::Move { dst, src } => {
                    hints.add_virtual_affinity(*dst, *src, block_weight);
                }
                Inst::Phi { dst, incoming } => {
                    for (pred, value) in incoming {
                        let Operand::Reg(src) = value else {
                            continue;
                        };
                        let weight = label_to_index
                            .get(pred.as_str())
                            .map_or(block_weight, |index| block_weights[*index]);
                        hints.add_virtual_affinity(*dst, *src, weight);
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
                        hints.add_physical_affinity(*reg, arg_reg, block_weight);
                    }
                    if let Some(dst) = dst {
                        hints.add_physical_affinity(*dst, Reg::A0, block_weight);
                    }
                }
                _ => {}
            }
        }

        if let Some(Terminator::Ret {
            value: Some(Operand::Reg(reg)),
        }) = &block.terminator
        {
            hints.add_physical_affinity(*reg, Reg::A0, block_weight);
        }
    }

    hints
}

fn ordered_reg_pair(lhs: VirtualReg, rhs: VirtualReg) -> (VirtualReg, VirtualReg) {
    if lhs.index() <= rhs.index() {
        (lhs, rhs)
    } else {
        (rhs, lhs)
    }
}

#[derive(Clone, Debug)]
struct Coalescing {
    parent: HashMap<VirtualReg, VirtualReg>,
}

impl Coalescing {
    fn new(regs: impl IntoIterator<Item = VirtualReg>) -> Self {
        Self {
            parent: regs.into_iter().map(|reg| (reg, reg)).collect(),
        }
    }

    fn find(&self, reg: VirtualReg) -> VirtualReg {
        let mut root = reg;
        while let Some(parent) = self.parent.get(&root).copied() {
            if parent == root {
                return root;
            }
            root = parent;
        }
        reg
    }

    fn union(&mut self, lhs: VirtualReg, rhs: VirtualReg) {
        let lhs = self.find(lhs);
        let rhs = self.find(rhs);
        if lhs == rhs {
            return;
        }

        let (root, child) = if lhs.index() <= rhs.index() {
            (lhs, rhs)
        } else {
            (rhs, lhs)
        };
        self.parent.insert(child, root);
    }

    fn classes(
        &self,
        regs: impl IntoIterator<Item = VirtualReg>,
    ) -> HashMap<VirtualReg, Vec<VirtualReg>> {
        let mut classes = HashMap::<VirtualReg, Vec<VirtualReg>>::new();
        for reg in regs {
            classes.entry(self.find(reg)).or_default().push(reg);
        }
        for members in classes.values_mut() {
            members.sort_by_key(|reg| reg.index());
        }
        classes
    }
}

#[derive(Clone, Copy, Debug)]
struct CoalesceEdge {
    lhs: VirtualReg,
    rhs: VirtualReg,
    weight: u32,
}

fn coalesce_registers(
    function: &Function,
    graph: &InterferenceGraph,
    spill_costs: &SpillCosts,
    hints: &AllocationHints,
    pressure: &RegisterPressure,
) -> Coalescing {
    let regs = function.virtual_regs();
    let mut coalescing = Coalescing::new(regs.iter().copied());
    let mut edges = hints.coalesce_edges();
    edges.sort_by(|lhs, rhs| {
        rhs.weight
            .cmp(&lhs.weight)
            .then_with(|| lhs.lhs.index().cmp(&rhs.lhs.index()))
            .then_with(|| lhs.rhs.index().cmp(&rhs.rhs.index()))
    });

    for edge in edges {
        if can_coalesce(
            edge,
            &regs,
            graph,
            spill_costs,
            hints,
            pressure,
            &coalescing,
        ) {
            coalescing.union(edge.lhs, edge.rhs);
        }
    }

    coalescing
}

fn can_coalesce(
    edge: CoalesceEdge,
    regs: &HashSet<VirtualReg>,
    graph: &InterferenceGraph,
    spill_costs: &SpillCosts,
    hints: &AllocationHints,
    pressure: &RegisterPressure,
    coalescing: &Coalescing,
) -> bool {
    let lhs = coalescing.find(edge.lhs);
    let rhs = coalescing.find(edge.rhs);
    if lhs == rhs {
        return false;
    }

    let classes = coalescing.classes(regs.iter().copied());
    let lhs_members = &classes[&lhs];
    let rhs_members = &classes[&rhs];
    if classes_interfere(lhs_members, rhs_members, graph) {
        return false;
    }
    if abi_preference_would_be_blocked(lhs_members, rhs_members, graph, hints) {
        return false;
    }

    briggs_allows_merge(
        lhs_members,
        rhs_members,
        graph,
        coalescing,
        spill_costs,
        pressure,
    )
}

fn classes_interfere(
    lhs_members: &[VirtualReg],
    rhs_members: &[VirtualReg],
    graph: &InterferenceGraph,
) -> bool {
    let rhs = rhs_members.iter().copied().collect::<HashSet<_>>();
    lhs_members.iter().copied().any(|reg| {
        graph
            .virtual_neighbors(reg)
            .any(|neighbor| rhs.contains(&neighbor))
    })
}

fn abi_preference_would_be_blocked(
    lhs_members: &[VirtualReg],
    rhs_members: &[VirtualReg],
    graph: &InterferenceGraph,
    hints: &AllocationHints,
) -> bool {
    let lhs_preferences = hints.physical_preferences(lhs_members);
    let rhs_preferences = hints.physical_preferences(rhs_members);
    let lhs_blocked = physical_interferences(lhs_members, graph);
    let rhs_blocked = physical_interferences(rhs_members, graph);

    lhs_preferences.iter().any(|reg| rhs_blocked.contains(reg))
        || rhs_preferences.iter().any(|reg| lhs_blocked.contains(reg))
}

fn physical_interferences(members: &[VirtualReg], graph: &InterferenceGraph) -> HashSet<Reg> {
    members
        .iter()
        .copied()
        .flat_map(|member| graph.physical_neighbors(member))
        .collect()
}

fn briggs_allows_merge(
    lhs_members: &[VirtualReg],
    rhs_members: &[VirtualReg],
    graph: &InterferenceGraph,
    coalescing: &Coalescing,
    spill_costs: &SpillCosts,
    pressure: &RegisterPressure,
) -> bool {
    let mut members = lhs_members.to_vec();
    members.extend_from_slice(rhs_members);
    let blocked = physical_interferences(&members, graph);
    let available = ALLOCATABLE_REGS
        .iter()
        .filter(|reg| !blocked.contains(reg))
        .count();
    if available == 0 {
        return false;
    }

    let high_degree_neighbors = class_virtual_neighbors(&members, graph, coalescing)
        .into_iter()
        .filter(|neighbor| {
            class_degree_score(*neighbor, graph, coalescing, spill_costs, pressure) >= available
        })
        .count();
    high_degree_neighbors < available
}

fn class_virtual_neighbors(
    members: &[VirtualReg],
    graph: &InterferenceGraph,
    coalescing: &Coalescing,
) -> HashSet<VirtualReg> {
    let member_roots = members
        .iter()
        .copied()
        .map(|member| coalescing.find(member))
        .collect::<HashSet<_>>();
    members
        .iter()
        .copied()
        .flat_map(|member| graph.virtual_neighbors(member))
        .map(|neighbor| coalescing.find(neighbor))
        .filter(|neighbor| !member_roots.contains(neighbor))
        .collect()
}

fn class_degree_score(
    root: VirtualReg,
    graph: &InterferenceGraph,
    coalescing: &Coalescing,
    spill_costs: &SpillCosts,
    pressure: &RegisterPressure,
) -> usize {
    let pressure_bonus = pressure.get(&root).copied().unwrap_or_default();
    let spill_bonus = spill_costs.get(&root).copied().unwrap_or_default();
    class_degree(root, graph, coalescing)
        .saturating_add(usize::from((pressure_bonus > 0) || (spill_bonus > 1)))
}

fn color_coalesced_classes(
    function: &Function,
    graph: &InterferenceGraph,
    spill_costs: &SpillCosts,
    hints: &AllocationHints,
    pressure: &RegisterPressure,
    coalescing: &Coalescing,
) -> HashMap<VirtualReg, RegLocation> {
    let regs = function.virtual_regs();
    let classes = coalescing.classes(regs.iter().copied());
    let mut roots = classes.keys().copied().collect::<Vec<_>>();
    roots.sort_by(|lhs, rhs| {
        compare_class_allocation_priority(
            *lhs,
            *rhs,
            &classes,
            graph,
            spill_costs,
            pressure,
            coalescing,
        )
    });

    let mut class_locations = HashMap::<VirtualReg, RegLocation>::new();
    for root in roots {
        let members = &classes[&root];
        let unavailable =
            unavailable_registers_for_class(root, members, graph, coalescing, &class_locations);
        let location =
            candidate_registers_for_class(root, members, hints, coalescing, &class_locations)
                .into_iter()
                .find(|candidate| !unavailable.contains(candidate))
                .map_or(RegLocation::Spill, RegLocation::Phys);
        class_locations.insert(root, location);
    }

    let mut locations = HashMap::new();
    for (root, members) in classes {
        let location = class_locations
            .get(&root)
            .copied()
            .unwrap_or(RegLocation::Spill);
        for member in members {
            locations.insert(member, location);
        }
    }
    locations
}

fn unavailable_registers_for_class(
    root: VirtualReg,
    members: &[VirtualReg],
    graph: &InterferenceGraph,
    coalescing: &Coalescing,
    class_locations: &HashMap<VirtualReg, RegLocation>,
) -> HashSet<Reg> {
    let mut unavailable = physical_interferences(members, graph);
    for member in members {
        for neighbor in graph.virtual_neighbors(*member) {
            let neighbor_root = coalescing.find(neighbor);
            if neighbor_root == root {
                continue;
            }
            if let Some(RegLocation::Phys(reg)) = class_locations.get(&neighbor_root) {
                unavailable.insert(*reg);
            }
        }
    }
    unavailable
}

fn compare_class_allocation_priority(
    lhs: VirtualReg,
    rhs: VirtualReg,
    classes: &HashMap<VirtualReg, Vec<VirtualReg>>,
    graph: &InterferenceGraph,
    spill_costs: &SpillCosts,
    pressure: &RegisterPressure,
    coalescing: &Coalescing,
) -> std::cmp::Ordering {
    let lhs_cost = class_cost(lhs, classes, spill_costs, pressure).max(1);
    let rhs_cost = class_cost(rhs, classes, spill_costs, pressure).max(1);
    let lhs_degree = class_degree(lhs, graph, coalescing);
    let rhs_degree = class_degree(rhs, graph, coalescing);
    let lhs_degree_score = u64::try_from(lhs_degree).unwrap_or(u64::MAX - 1);
    let rhs_degree_score = u64::try_from(rhs_degree).unwrap_or(u64::MAX - 1);
    let lhs_score = lhs_cost.saturating_mul(rhs_degree_score.saturating_add(1));
    let rhs_score = rhs_cost.saturating_mul(lhs_degree_score.saturating_add(1));

    match lhs_score.cmp(&rhs_score) {
        std::cmp::Ordering::Greater => std::cmp::Ordering::Less,
        std::cmp::Ordering::Less => std::cmp::Ordering::Greater,
        std::cmp::Ordering::Equal => rhs_degree
            .cmp(&lhs_degree)
            .then_with(|| lhs.index().cmp(&rhs.index())),
    }
}

fn class_cost(
    root: VirtualReg,
    classes: &HashMap<VirtualReg, Vec<VirtualReg>>,
    spill_costs: &SpillCosts,
    pressure: &RegisterPressure,
) -> u64 {
    classes
        .get(&root)
        .into_iter()
        .flat_map(|members| members.iter())
        .map(|member| {
            u64::from(spill_costs.get(member).copied().unwrap_or(1))
                .saturating_add(u64::from(pressure.get(member).copied().unwrap_or_default()))
        })
        .fold(0_u64, u64::saturating_add)
}

fn class_degree(root: VirtualReg, graph: &InterferenceGraph, coalescing: &Coalescing) -> usize {
    let mut degree = HashSet::<InterferenceNode>::new();
    for (node, neighbors) in &graph.edges {
        let InterferenceNode::Virtual(reg) = node else {
            continue;
        };
        if coalescing.find(*reg) != root {
            continue;
        }
        for neighbor in neighbors {
            match neighbor {
                InterferenceNode::Virtual(reg) => {
                    let neighbor_root = coalescing.find(*reg);
                    if neighbor_root != root {
                        degree.insert(InterferenceNode::Virtual(neighbor_root));
                    }
                }
                InterferenceNode::Phys(reg) => {
                    degree.insert(InterferenceNode::Phys(*reg));
                }
            }
        }
    }
    degree.len()
}

fn candidate_registers_for_class(
    root: VirtualReg,
    members: &[VirtualReg],
    hints: &AllocationHints,
    coalescing: &Coalescing,
    class_locations: &HashMap<VirtualReg, RegLocation>,
) -> Vec<Reg> {
    let mut candidates = ALLOCATABLE_REGS.to_vec();
    candidates.sort_by(|lhs, rhs| {
        class_preference_score(*rhs, root, members, hints, coalescing, class_locations)
            .cmp(&class_preference_score(
                *lhs,
                root,
                members,
                hints,
                coalescing,
                class_locations,
            ))
            .then_with(|| reg_priority(*lhs).cmp(&reg_priority(*rhs)))
    });
    candidates
}

fn class_preference_score(
    candidate: Reg,
    root: VirtualReg,
    members: &[VirtualReg],
    hints: &AllocationHints,
    coalescing: &Coalescing,
    class_locations: &HashMap<VirtualReg, RegLocation>,
) -> u32 {
    let physical_score = members
        .iter()
        .filter_map(|member| hints.physical_affinities.get(member))
        .filter_map(|preferences| preferences.get(&candidate).copied())
        .fold(0_u32, u32::saturating_add);
    let virtual_score = hints
        .virtual_affinities
        .iter()
        .filter_map(|((lhs, rhs), weight)| {
            let lhs_root = coalescing.find(*lhs);
            let rhs_root = coalescing.find(*rhs);
            let partner = match (lhs_root == root, rhs_root == root) {
                (true, false) => rhs_root,
                (false, true) => lhs_root,
                _ => return None,
            };
            match class_locations.get(&partner) {
                Some(RegLocation::Phys(assigned)) if *assigned == candidate => Some(*weight),
                _ => None,
            }
        })
        .fold(0_u32, u32::saturating_add);

    physical_score.saturating_add(virtual_score)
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

fn reg_priority(reg: Reg) -> usize {
    ALLOCATABLE_REGS
        .iter()
        .position(|candidate| *candidate == reg)
        .unwrap_or(ALLOCATABLE_REGS.len())
}
