use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, Block, BlockPosition, BlockState, ControlFlowGraph, Data, DataflowAnalysis,
    Function, FunctionState, Global, Inst, InstPosition, LoadSource, Object, Operand, PhiIncoming,
    Program, Section, VirtualReg, analyze_dataflow, build_cfg,
};

pub(super) fn promote_memory_to_registers(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;
    changed |= promote_objects_to_registers(program);
    changed |= forward_memory_loads_to_registers(program, &pure_functions);
    changed
}

fn promote_objects_to_registers(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let promotable = promotable_objects(function);
        if promotable.is_empty() {
            continue;
        }

        let cfg = build_cfg(function).expect("mem2reg object promotion requires a valid CFG");
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(|reg| reg.index())
            .max()
            .map_or(1, |max| max + 1);
        for object in &promotable {
            let initial_value = VirtualReg(next_reg);
            next_reg += 1;
            let phi_regs = allocate_phi_regs(function, &cfg, &mut next_reg);
            let flow = analyze_promoted_value(function, object, initial_value, &phi_regs);
            rewrite_object(function, &cfg, object, initial_value, &phi_regs, &flow);
        }
        changed = true;
    }

    changed
}

#[derive(Clone, Debug, Default)]
struct ObjectUse {
    direct: bool,
    escaped: bool,
    invalid: bool,
}

fn promotable_objects(function: &Function) -> Vec<Object> {
    let mut uses = function
        .objects
        .iter()
        .cloned()
        .map(|object| (object, ObjectUse::default()))
        .collect::<HashMap<_, _>>();
    for block in &function.blocks {
        for inst in &block.insts {
            match inst {
                Inst::Load {
                    src: LoadSource::Address(Address::Object(object)),
                    ..
                }
                | Inst::Store {
                    dst: Address::Object(object),
                    ..
                } => {
                    if let Some(usage) = uses.get_mut(object) {
                        usage.direct = true;
                    }
                }
                Inst::Zero {
                    dst: Address::Object(object),
                    size,
                } => {
                    if let Some(usage) = uses.get_mut(object) {
                        usage.direct = true;
                        usage.invalid |= *size != 4;
                    }
                }
                Inst::AddrOf { src, .. } => {
                    if let Some(usage) = uses.get_mut(src) {
                        usage.escaped = true;
                    }
                }
                Inst::Phi { .. }
                | Inst::Move { .. }
                | Inst::Load { .. }
                | Inst::Store { .. }
                | Inst::Zero { .. }
                | Inst::Binary { .. }
                | Inst::Call { .. } => {}
            }
        }
    }

    let mut objects = Vec::new();
    for object in &function.objects {
        let usage = uses
            .get(object)
            .expect("object usage should exist for every function object");
        if object.size != 4 || !usage.direct || usage.escaped || usage.invalid {
            continue;
        }
        objects.push(object.clone());
    }
    objects.sort_by_key(|object| object.id);
    objects
}

type PhiRegs = HashMap<BlockPosition, VirtualReg>;

fn analyze_promoted_value(
    function: &Function,
    object: &Object,
    initial_value: VirtualReg,
    phi_regs: &PhiRegs,
) -> FunctionState<Operand, Operand> {
    let labels = function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label.clone(), BlockPosition(index)))
        .collect::<HashMap<_, _>>();
    let mut analysis = PromotedValueAnalysis {
        labels: &labels,
        object,
        initial_value,
        phi_regs,
    };
    analyze_dataflow(function, &mut analysis)
        .expect("mem2reg object promotion dataflow requires a valid CFG")
}

struct PromotedValueAnalysis<'a> {
    labels: &'a HashMap<String, BlockPosition>,
    object: &'a Object,
    initial_value: VirtualReg,
    phi_regs: &'a PhiRegs,
}

impl Default for Operand {
    fn default() -> Self {
        Self::Imm(0)
    }
}

impl DataflowAnalysis for PromotedValueAnalysis<'_> {
    type State = Operand;
    type Inst = Operand;

    fn entry_state(&mut self, _function: &Function) -> Self::State {
        Operand::Reg(self.initial_value)
    }

    fn merge_predecessors(&mut self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        match predecessors.as_slice() {
            [] => Operand::Reg(self.initial_value),
            [value] => value.clone(),
            _ => {
                let block_position = self.labels[&block.label];
                Operand::Reg(self.phi_regs[&block_position])
            }
        }
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut current = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());
        for inst in &block.insts {
            insts.push(current.clone());
            match inst {
                Inst::Store {
                    dst: Address::Object(object),
                    src,
                } if object == self.object => {
                    current = src.clone();
                }
                Inst::Zero {
                    dst: Address::Object(object),
                    size: 4,
                } if object == self.object => {
                    current = Operand::Imm(0);
                }
                _ => {}
            }
        }
        (
            BlockState {
                input,
                output: current,
            },
            insts,
        )
    }
}

fn rewrite_object(
    function: &mut Function,
    cfg: &ControlFlowGraph,
    promoted_object: &Object,
    initial_value: VirtualReg,
    phi_regs: &PhiRegs,
    flow: &FunctionState<Operand, Operand>,
) {
    for block_position in (0..function.blocks.len()).map(BlockPosition) {
        let old_insts = std::mem::take(&mut function.blocks[block_position.0].insts);
        let phi_prefix_len = old_insts
            .iter()
            .take_while(|inst| matches!(inst, Inst::Phi { .. }))
            .count();
        let mut new_insts = Vec::with_capacity(old_insts.len() + 2);

        new_insts.extend(old_insts[..phi_prefix_len].iter().cloned());
        if let Some(phi) = object_block_phi_inst(function, cfg, phi_regs, flow, block_position) {
            new_insts.push(phi);
        }
        if block_position.0 == 0 {
            new_insts.push(assign_operand(initial_value, Operand::Imm(0)));
        }

        for (inst_index, inst) in old_insts.into_iter().enumerate().skip(phi_prefix_len) {
            let inst_position = InstPosition(block_position.0, inst_index);
            match inst {
                Inst::Load {
                    dst,
                    src: LoadSource::Address(Address::Object(object)),
                } => {
                    if &object == promoted_object {
                        new_insts.push(assign_operand(dst, flow.insts[&inst_position].clone()));
                    } else {
                        new_insts.push(Inst::Load {
                            dst,
                            src: LoadSource::Address(Address::Object(object)),
                        });
                    }
                }
                Inst::Store {
                    dst: Address::Object(object),
                    src,
                } => {
                    if &object != promoted_object {
                        new_insts.push(Inst::Store {
                            dst: Address::Object(object),
                            src,
                        });
                    }
                }
                Inst::Zero {
                    dst: Address::Object(object),
                    size: 4,
                } => {
                    if &object != promoted_object {
                        new_insts.push(Inst::Zero {
                            dst: Address::Object(object),
                            size: 4,
                        });
                    }
                }
                inst => new_insts.push(inst),
            }
        }

        function.blocks[block_position.0].insts = new_insts;
    }
}

fn object_block_phi_inst(
    function: &Function,
    cfg: &ControlFlowGraph,
    phi_regs: &PhiRegs,
    flow: &FunctionState<Operand, Operand>,
    block: BlockPosition,
) -> Option<Inst> {
    let predecessors = &cfg.predecessors[&block];
    if predecessors.len() < 2 {
        return None;
    }
    let reg = phi_regs[&block];
    if flow.blocks[&block].input != Operand::Reg(reg) {
        return None;
    }

    let incoming = predecessors
        .iter()
        .map(|predecessor| {
            (
                function.blocks[predecessor.0].label.clone(),
                flow.blocks[predecessor].output.clone(),
            )
        })
        .collect::<PhiIncoming>();
    Some(Inst::Phi { dst: reg, incoming })
}

fn forward_memory_loads_to_registers(
    program: &mut Program,
    pure_functions: &HashSet<String>,
) -> bool {
    let initial_values = scalar_global_initial_values(program);

    let mut changed = false;
    for function in &mut program.functions {
        let pointer_flow = analyze_pointer_facts(function);
        let used_places = loaded_memory_places(function, &pointer_flow);
        if used_places.is_empty() {
            continue;
        }

        let cfg = build_cfg(function).expect("mem2reg memory forwarding requires a valid CFG");
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(|reg| reg.index())
            .max()
            .map_or(1, |max| max + 1);

        for place in used_places {
            let entry_value = initial_memory_value(function, &place, &initial_values);
            let phi_regs = allocate_phi_regs(function, &cfg, &mut next_reg);
            let flow = analyze_memory_value(
                function,
                place.clone(),
                entry_value,
                &phi_regs,
                pure_functions,
            );
            if !has_replaceable_memory_load(function, &place, &flow) {
                continue;
            }
            changed |= rewrite_memory_loads(function, &cfg, &place, &phi_regs, &flow);
        }
    }

    changed
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum TrackedValue {
    #[default]
    Unknown,
    Known(Operand),
}

fn scalar_global_initial_values(program: &Program) -> HashMap<MemoryPlace, Operand> {
    program
        .globals
        .iter()
        .filter_map(|global| {
            scalar_global_initial_value(global).map(|value| {
                (
                    MemoryPlace {
                        base: MemoryBase::Global(global.label.clone()),
                        offset: 0,
                    },
                    value,
                )
            })
        })
        .collect()
}

fn scalar_global_initial_value(global: &Global) -> Option<Operand> {
    match (global.section, global.data.as_slice()) {
        (Section::Data, [Data::Word(value)]) => Some(Operand::Imm(*value)),
        (Section::Bss, [Data::Zero(4)]) | (Section::Data, [Data::Zero(4)]) => Some(Operand::Imm(0)),
        _ => None,
    }
}

fn initial_memory_value(
    function: &Function,
    place: &MemoryPlace,
    initial_values: &HashMap<MemoryPlace, Operand>,
) -> TrackedValue {
    if function.label == "main" {
        initial_values
            .get(place)
            .cloned()
            .map_or(TrackedValue::Unknown, TrackedValue::Known)
    } else {
        TrackedValue::Unknown
    }
}

fn loaded_memory_places(
    function: &Function,
    pointer_flow: &FunctionState<PointerFacts, PointerFacts>,
) -> Vec<MemoryPlace> {
    let mut places = HashSet::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let Inst::Load {
                src: LoadSource::Address(address),
                ..
            } = inst
            else {
                continue;
            };
            let facts = &pointer_flow.insts[&InstPosition(block_index, inst_index)];
            if let Some(place) = resolve_address(address, facts) {
                places.insert(place);
            }
        }
    }

    let mut places = places.into_iter().collect::<Vec<_>>();
    places.sort();
    places
}

fn analyze_pointer_facts(function: &Function) -> FunctionState<PointerFacts, PointerFacts> {
    let mut analysis = PointerFactsAnalysis;
    analyze_dataflow(function, &mut analysis)
        .expect("mem2reg pointer fact analysis requires a valid CFG")
}

struct PointerFactsAnalysis;

impl DataflowAnalysis for PointerFactsAnalysis {
    type State = PointerFacts;
    type Inst = PointerFacts;

    fn merge_predecessors(
        &mut self,
        _block: &Block,
        predecessors: Vec<Self::State>,
    ) -> Self::State {
        merge_pointer_facts(predecessors)
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut current = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());
        for inst in &block.insts {
            insts.push(current.clone());
            update_pointer_facts(&mut current, inst);
        }
        (
            BlockState {
                input,
                output: current,
            },
            insts,
        )
    }
}

fn analyze_memory_value(
    function: &Function,
    place: MemoryPlace,
    entry_value: TrackedValue,
    phi_regs: &PhiRegs,
    pure_functions: &HashSet<String>,
) -> FunctionState<MemoryState, MemoryInstState> {
    let labels = function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label.clone(), BlockPosition(index)))
        .collect::<HashMap<_, _>>();
    let mut analysis = MemoryValueAnalysis {
        labels: &labels,
        place,
        entry_value,
        phi_regs,
        pure_functions,
    };
    analyze_dataflow(function, &mut analysis)
        .expect("mem2reg memory forwarding dataflow requires a valid CFG")
}

struct MemoryValueAnalysis<'a> {
    labels: &'a HashMap<String, BlockPosition>,
    place: MemoryPlace,
    entry_value: TrackedValue,
    phi_regs: &'a PhiRegs,
    pure_functions: &'a HashSet<String>,
}

impl DataflowAnalysis for MemoryValueAnalysis<'_> {
    type State = MemoryState;
    type Inst = MemoryInstState;

    fn entry_state(&mut self, _function: &Function) -> Self::State {
        MemoryState {
            value: self.entry_value.clone(),
            pointer_facts: PointerFacts::default(),
        }
    }

    fn merge_predecessors(&mut self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        let mut known_values = Vec::new();
        let mut pointer_inputs = Vec::new();
        let mut has_unknown_value = false;
        for state in predecessors {
            pointer_inputs.push(state.pointer_facts);
            match state.value {
                TrackedValue::Known(value) => known_values.push(value),
                TrackedValue::Unknown => has_unknown_value = true,
            }
        }

        let value = if has_unknown_value {
            TrackedValue::Unknown
        } else {
            match known_values.as_slice() {
                [] => TrackedValue::Unknown,
                [value] => TrackedValue::Known(value.clone()),
                [first, rest @ ..] if rest.iter().all(|value| value == first) => {
                    TrackedValue::Known(first.clone())
                }
                _ => {
                    let block_position = self.labels[&block.label];
                    TrackedValue::Known(Operand::Reg(self.phi_regs[&block_position]))
                }
            }
        };
        MemoryState {
            value,
            pointer_facts: merge_pointer_facts(pointer_inputs),
        }
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut current = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            insts.push(MemoryInstState {
                value: current.value.clone(),
                pointer_facts: current.pointer_facts.clone(),
            });
            match inst {
                Inst::Load {
                    dst,
                    src: LoadSource::Address(address),
                } if resolve_address(address, &current.pointer_facts)
                    == Some(self.place.clone()) =>
                {
                    current.value = TrackedValue::Known(Operand::Reg(*dst));
                }
                Inst::Store { dst, src } => {
                    match memory_write_effect(dst, 4, &current.pointer_facts, &self.place) {
                        MemoryWriteEffect::Exact => {
                            current.value = TrackedValue::Known(src.clone());
                        }
                        MemoryWriteEffect::MayAlias => {
                            current.value = TrackedValue::Unknown;
                        }
                        MemoryWriteEffect::NoAlias => {}
                    }
                }
                Inst::Zero { dst, size } => {
                    match memory_write_effect(dst, *size, &current.pointer_facts, &self.place) {
                        MemoryWriteEffect::Exact => {
                            current.value = if *size == 4 {
                                TrackedValue::Known(Operand::Imm(0))
                            } else {
                                TrackedValue::Unknown
                            };
                        }
                        MemoryWriteEffect::MayAlias => {
                            current.value = TrackedValue::Unknown;
                        }
                        MemoryWriteEffect::NoAlias => {}
                    }
                }
                Inst::Call { callee, .. } if !self.pure_functions.contains(callee) => {
                    current.value = TrackedValue::Unknown;
                }
                _ => {}
            }
            update_pointer_facts(&mut current.pointer_facts, inst);
        }

        (
            BlockState {
                input,
                output: current,
            },
            insts,
        )
    }
}

fn has_replaceable_memory_load(
    function: &Function,
    promoted_place: &MemoryPlace,
    flow: &FunctionState<MemoryState, MemoryInstState>,
) -> bool {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let Inst::Load {
                src: LoadSource::Address(address),
                ..
            } = inst
            else {
                continue;
            };
            let inst_state = &flow.insts[&InstPosition(block_index, inst_index)];
            if resolve_address(address, &inst_state.pointer_facts) == Some(promoted_place.clone())
                && matches!(inst_state.value, TrackedValue::Known(_))
            {
                return true;
            }
        }
    }
    false
}

fn rewrite_memory_loads(
    function: &mut Function,
    cfg: &ControlFlowGraph,
    promoted_place: &MemoryPlace,
    phi_regs: &PhiRegs,
    flow: &FunctionState<MemoryState, MemoryInstState>,
) -> bool {
    let mut changed = false;
    for block_position in (0..function.blocks.len()).map(BlockPosition) {
        let old_insts = std::mem::take(&mut function.blocks[block_position.0].insts);
        let phi_prefix_len = old_insts
            .iter()
            .take_while(|inst| matches!(inst, Inst::Phi { .. }))
            .count();
        let mut new_insts = Vec::with_capacity(old_insts.len() + 1);

        new_insts.extend(old_insts[..phi_prefix_len].iter().cloned());
        if let Some(phi) = memory_block_phi_inst(function, cfg, phi_regs, flow, block_position) {
            new_insts.push(phi);
            changed = true;
        }

        for (inst_index, inst) in old_insts.into_iter().enumerate().skip(phi_prefix_len) {
            let inst_position = InstPosition(block_position.0, inst_index);
            match inst {
                Inst::Load {
                    dst,
                    src: LoadSource::Address(address),
                } if resolve_address(&address, &flow.insts[&inst_position].pointer_facts)
                    == Some(promoted_place.clone()) =>
                {
                    match flow.insts[&inst_position].value.clone() {
                        TrackedValue::Known(value) => {
                            new_insts.push(assign_operand(dst, value));
                            changed = true;
                        }
                        TrackedValue::Unknown => new_insts.push(Inst::Load {
                            dst,
                            src: LoadSource::Address(address),
                        }),
                    }
                }
                inst => new_insts.push(inst),
            }
        }

        function.blocks[block_position.0].insts = new_insts;
    }
    changed
}

fn memory_block_phi_inst(
    function: &Function,
    cfg: &ControlFlowGraph,
    phi_regs: &PhiRegs,
    flow: &FunctionState<MemoryState, MemoryInstState>,
    block: BlockPosition,
) -> Option<Inst> {
    let predecessors = &cfg.predecessors[&block];
    if predecessors.len() < 2 {
        return None;
    }
    let reg = phi_regs[&block];
    if flow.blocks[&block].input.value != TrackedValue::Known(Operand::Reg(reg)) {
        return None;
    }

    let mut incoming = PhiIncoming::new();
    for predecessor in predecessors {
        let TrackedValue::Known(value) = flow.blocks[predecessor].output.value.clone() else {
            return None;
        };
        incoming.insert(function.blocks[predecessor.0].label.clone(), value);
    }
    Some(Inst::Phi { dst: reg, incoming })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MemoryState {
    value: TrackedValue,
    pointer_facts: PointerFacts,
}

#[derive(Clone, Debug, Default)]
struct MemoryInstState {
    value: TrackedValue,
    pointer_facts: PointerFacts,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct MemoryPlace {
    base: MemoryBase,
    offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum MemoryBase {
    Global(String),
    Object(u32),
    Reg(VirtualReg),
}

type PointerFacts = HashMap<VirtualReg, PointerFact>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PointerFact {
    base: MemoryBase,
    offset: Option<i32>,
}

fn resolve_address(address: &Address, pointer_facts: &PointerFacts) -> Option<MemoryPlace> {
    match address {
        Address::Global(label) => Some(MemoryPlace {
            base: MemoryBase::Global(label.clone()),
            offset: 0,
        }),
        Address::Object(object) => Some(MemoryPlace {
            base: MemoryBase::Object(object.id),
            offset: 0,
        }),
        Address::Mem(mem) => {
            let Some(fact) = pointer_facts.get(&mem.base) else {
                return Some(MemoryPlace {
                    base: MemoryBase::Reg(mem.base),
                    offset: mem.offset,
                });
            };
            let Some(fact_offset) = fact.offset else {
                return Some(MemoryPlace {
                    base: MemoryBase::Reg(mem.base),
                    offset: mem.offset,
                });
            };
            Some(MemoryPlace {
                base: fact.base.clone(),
                offset: fact_offset.checked_add(mem.offset)?,
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemoryWriteEffect {
    Exact,
    MayAlias,
    NoAlias,
}

fn memory_write_effect(
    address: &Address,
    size: usize,
    pointer_facts: &PointerFacts,
    tracked: &MemoryPlace,
) -> MemoryWriteEffect {
    let Some(write_place) = resolve_address(address, pointer_facts) else {
        return MemoryWriteEffect::MayAlias;
    };
    if write_place.base == tracked.base {
        if !memory_write_overlaps(&write_place, size, tracked) {
            return MemoryWriteEffect::NoAlias;
        }
        if write_place.offset == tracked.offset {
            return MemoryWriteEffect::Exact;
        }
        return MemoryWriteEffect::MayAlias;
    }
    if memory_bases_may_alias(&write_place.base, &tracked.base) {
        MemoryWriteEffect::MayAlias
    } else {
        MemoryWriteEffect::NoAlias
    }
}

fn memory_bases_may_alias(lhs: &MemoryBase, rhs: &MemoryBase) -> bool {
    match (lhs, rhs) {
        (MemoryBase::Global(lhs), MemoryBase::Global(rhs)) => lhs == rhs,
        (MemoryBase::Object(lhs), MemoryBase::Object(rhs)) => lhs == rhs,
        (MemoryBase::Global(_), MemoryBase::Object(_))
        | (MemoryBase::Object(_), MemoryBase::Global(_)) => false,
        (MemoryBase::Reg(_), _) | (_, MemoryBase::Reg(_)) => true,
    }
}

fn memory_write_overlaps(
    write_place: &MemoryPlace,
    write_size: usize,
    tracked: &MemoryPlace,
) -> bool {
    if write_place.base != tracked.base {
        return false;
    }
    let Ok(write_size) = i32::try_from(write_size) else {
        return true;
    };
    let Some(write_end) = write_place.offset.checked_add(write_size) else {
        return true;
    };
    let Some(tracked_end) = tracked.offset.checked_add(4) else {
        return true;
    };
    write_place.offset < tracked_end && tracked.offset < write_end
}

fn merge_pointer_facts(inputs: Vec<PointerFacts>) -> PointerFacts {
    let Some((first, rest)) = inputs.split_first() else {
        return PointerFacts::default();
    };

    let mut merged = PointerFacts::default();
    for (reg, base) in first {
        if rest.iter().all(|facts| facts.get(reg) == Some(base)) {
            merged.insert(*reg, base.clone());
        }
    }
    merged
}

fn update_pointer_facts(pointer_facts: &mut PointerFacts, inst: &Inst) {
    match inst {
        Inst::Phi { dst, .. } | Inst::Call { dst: Some(dst), .. } => {
            pointer_facts.remove(dst);
        }
        Inst::Move { dst, src } => {
            let fact = operand_pointer_fact(pointer_facts, &Operand::Reg(*src))
                .expect("register operands always have a fallback pointer fact");
            set_pointer_fact(pointer_facts, *dst, Some(fact));
        }
        Inst::Load { dst, src } => match src {
            LoadSource::Label(label) => {
                pointer_facts.insert(
                    *dst,
                    PointerFact {
                        base: MemoryBase::Global(label.clone()),
                        offset: Some(0),
                    },
                );
            }
            LoadSource::Imm(_) | LoadSource::Address(_) => {
                pointer_facts.remove(dst);
            }
        },
        Inst::AddrOf { dst, src } => {
            pointer_facts.insert(
                *dst,
                PointerFact {
                    base: MemoryBase::Object(src.id),
                    offset: Some(0),
                },
            );
        }
        Inst::Binary { op, dst, lhs, rhs } => {
            let fact = binary_pointer_fact(pointer_facts, *op, lhs, rhs);
            set_pointer_fact(pointer_facts, *dst, fact);
        }
        Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { dst: None, .. } => {}
    }
}

fn binary_pointer_fact(
    pointer_facts: &PointerFacts,
    op: BinaryOp,
    lhs: &Operand,
    rhs: &Operand,
) -> Option<PointerFact> {
    match op {
        BinaryOp::Add => add_pointer_offset(pointer_facts, lhs, rhs)
            .or_else(|| add_pointer_offset(pointer_facts, rhs, lhs)),
        BinaryOp::Sub => subtract_pointer_offset(pointer_facts, lhs, rhs),
        BinaryOp::Mul
        | BinaryOp::Div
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

fn add_pointer_offset(
    pointer_facts: &PointerFacts,
    pointer_operand: &Operand,
    offset_operand: &Operand,
) -> Option<PointerFact> {
    if operand_pointer_fact(pointer_facts, offset_operand).is_some() {
        return None;
    }
    let mut fact = operand_pointer_fact(pointer_facts, pointer_operand)?;
    fact.offset = match (fact.offset, offset_operand) {
        (Some(offset), Operand::Imm(delta)) => offset.checked_add(*delta),
        (Some(_), Operand::Reg(_)) | (None, _) => None,
    };
    Some(fact)
}

fn subtract_pointer_offset(
    pointer_facts: &PointerFacts,
    pointer_operand: &Operand,
    offset_operand: &Operand,
) -> Option<PointerFact> {
    if operand_pointer_fact(pointer_facts, offset_operand).is_some() {
        return None;
    }
    let mut fact = operand_pointer_fact(pointer_facts, pointer_operand)?;
    fact.offset = match (fact.offset, offset_operand) {
        (Some(offset), Operand::Imm(delta)) => offset.checked_sub(*delta),
        (Some(_), Operand::Reg(_)) | (None, _) => None,
    };
    Some(fact)
}

fn operand_pointer_fact(pointer_facts: &PointerFacts, operand: &Operand) -> Option<PointerFact> {
    match operand {
        Operand::Reg(reg) => Some(
            pointer_facts
                .get(reg)
                .cloned()
                .unwrap_or_else(|| PointerFact {
                    base: MemoryBase::Reg(*reg),
                    offset: Some(0),
                }),
        ),
        Operand::Imm(_) => None,
    }
}

fn set_pointer_fact(pointer_facts: &mut PointerFacts, dst: VirtualReg, fact: Option<PointerFact>) {
    match fact {
        Some(fact) => {
            pointer_facts.insert(dst, fact);
        }
        None => {
            pointer_facts.remove(&dst);
        }
    }
}

fn allocate_phi_regs(function: &Function, cfg: &ControlFlowGraph, next_reg: &mut u32) -> PhiRegs {
    let mut phi_regs = HashMap::new();
    for block_position in (0..function.blocks.len()).map(BlockPosition) {
        if cfg.predecessors[&block_position].len() < 2 {
            continue;
        }
        let reg = VirtualReg(*next_reg);
        *next_reg += 1;
        phi_regs.insert(block_position, reg);
    }
    phi_regs
}

fn assign_operand(dst: VirtualReg, src: Operand) -> Inst {
    match src {
        Operand::Reg(src) => Inst::Move { dst, src },
        Operand::Imm(value) => Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        },
    }
}
