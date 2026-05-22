use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, Block, BlockPosition, BlockState, ControlFlowGraph, Data, DataflowAnalysis, Function,
    FunctionState, Global, Inst, InstPosition, LoadSource, Object, Operand, PhiIncoming, Program,
    Section, VirtualReg, analyze_dataflow, build_cfg,
};

pub(super) fn promote_memory_to_registers(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;
    changed |= promote_objects_to_registers(program);
    changed |= promote_global_loads_to_registers(program, &pure_functions);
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

fn promote_global_loads_to_registers(
    program: &mut Program,
    pure_functions: &HashSet<String>,
) -> bool {
    let initial_values = scalar_global_initial_values(program);
    if initial_values.is_empty() {
        return false;
    }

    let mut changed = false;
    for function in &mut program.functions {
        let used_globals = direct_global_loads(function)
            .into_iter()
            .filter(|label| initial_values.contains_key(label))
            .collect::<Vec<_>>();
        if used_globals.is_empty() {
            continue;
        }

        let cfg = build_cfg(function).expect("mem2reg global promotion requires a valid CFG");
        let mut next_reg = function
            .virtual_regs()
            .into_iter()
            .map(|reg| reg.index())
            .max()
            .map_or(1, |max| max + 1);

        for label in used_globals {
            let entry_value = if function.label == "main" {
                TrackedValue::Known(initial_values[&label].clone())
            } else {
                TrackedValue::Unknown
            };
            let phi_regs = allocate_phi_regs(function, &cfg, &mut next_reg);
            let flow =
                analyze_global_value(function, &label, entry_value, &phi_regs, pure_functions);
            if !has_replaceable_load(function, &label, &flow) {
                continue;
            }
            changed |= rewrite_global_loads(function, &cfg, &label, &phi_regs, &flow);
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

fn scalar_global_initial_values(program: &Program) -> HashMap<String, Operand> {
    program
        .globals
        .iter()
        .filter_map(|global| {
            scalar_global_initial_value(global).map(|value| (global.label.clone(), value))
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

fn direct_global_loads(function: &Function) -> Vec<String> {
    let mut labels = HashSet::new();
    for block in &function.blocks {
        for inst in &block.insts {
            if let Inst::Load {
                src: LoadSource::Address(Address::Global(label)),
                ..
            } = inst
            {
                labels.insert(label.clone());
            }
        }
    }
    let mut labels = labels.into_iter().collect::<Vec<_>>();
    labels.sort();
    labels
}

fn analyze_global_value(
    function: &Function,
    label: &str,
    entry_value: TrackedValue,
    phi_regs: &PhiRegs,
    pure_functions: &HashSet<String>,
) -> FunctionState<TrackedValue, TrackedValue> {
    let labels = function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label.clone(), BlockPosition(index)))
        .collect::<HashMap<_, _>>();
    let mut analysis = GlobalValueAnalysis {
        labels: &labels,
        label,
        entry_value,
        phi_regs,
        pure_functions,
    };
    analyze_dataflow(function, &mut analysis)
        .expect("mem2reg global promotion dataflow requires a valid CFG")
}

struct GlobalValueAnalysis<'a> {
    labels: &'a HashMap<String, BlockPosition>,
    label: &'a str,
    entry_value: TrackedValue,
    phi_regs: &'a PhiRegs,
    pure_functions: &'a HashSet<String>,
}

impl DataflowAnalysis for GlobalValueAnalysis<'_> {
    type State = TrackedValue;
    type Inst = TrackedValue;

    fn entry_state(&mut self, _function: &Function) -> Self::State {
        self.entry_value.clone()
    }

    fn merge_predecessors(&mut self, block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        let mut known_values = Vec::new();
        for value in predecessors {
            match value {
                TrackedValue::Known(value) => known_values.push(value),
                TrackedValue::Unknown => return TrackedValue::Unknown,
            }
        }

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
                    dst: Address::Global(label),
                    src,
                } if label == self.label => current = TrackedValue::Known(src.clone()),
                Inst::Zero {
                    dst: Address::Global(label),
                    size: 4,
                } if label == self.label => current = TrackedValue::Known(Operand::Imm(0)),
                Inst::Zero {
                    dst: Address::Global(label),
                    ..
                } if label == self.label => current = TrackedValue::Unknown,
                Inst::Load {
                    dst,
                    src: LoadSource::Address(Address::Global(label)),
                } if label == self.label => current = TrackedValue::Known(Operand::Reg(*dst)),
                Inst::Store {
                    dst: Address::Mem(_),
                    ..
                }
                | Inst::Zero {
                    dst: Address::Mem(_),
                    ..
                } => current = TrackedValue::Unknown,
                Inst::Call { callee, .. } if !self.pure_functions.contains(callee) => {
                    current = TrackedValue::Unknown;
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

fn has_replaceable_load(
    function: &Function,
    promoted_label: &str,
    flow: &FunctionState<TrackedValue, TrackedValue>,
) -> bool {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            if matches!(
                inst,
                Inst::Load {
                    src: LoadSource::Address(Address::Global(label)),
                    ..
                } if label == promoted_label
            ) && matches!(
                flow.insts[&InstPosition(block_index, inst_index)],
                TrackedValue::Known(_)
            ) {
                return true;
            }
        }
    }
    false
}

fn rewrite_global_loads(
    function: &mut Function,
    cfg: &ControlFlowGraph,
    promoted_label: &str,
    phi_regs: &PhiRegs,
    flow: &FunctionState<TrackedValue, TrackedValue>,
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
        if let Some(phi) = global_block_phi_inst(function, cfg, phi_regs, flow, block_position) {
            new_insts.push(phi);
            changed = true;
        }

        for (inst_index, inst) in old_insts.into_iter().enumerate().skip(phi_prefix_len) {
            let inst_position = InstPosition(block_position.0, inst_index);
            match inst {
                Inst::Load {
                    dst,
                    src: LoadSource::Address(Address::Global(label)),
                } if label == promoted_label => match flow.insts[&inst_position].clone() {
                    TrackedValue::Known(value) => {
                        new_insts.push(assign_operand(dst, value));
                        changed = true;
                    }
                    TrackedValue::Unknown => new_insts.push(Inst::Load {
                        dst,
                        src: LoadSource::Address(Address::Global(label)),
                    }),
                },
                inst => new_insts.push(inst),
            }
        }

        function.blocks[block_position.0].insts = new_insts;
    }
    changed
}

fn global_block_phi_inst(
    function: &Function,
    cfg: &ControlFlowGraph,
    phi_regs: &PhiRegs,
    flow: &FunctionState<TrackedValue, TrackedValue>,
    block: BlockPosition,
) -> Option<Inst> {
    let predecessors = &cfg.predecessors[&block];
    if predecessors.len() < 2 {
        return None;
    }
    let reg = phi_regs[&block];
    if flow.blocks[&block].input != TrackedValue::Known(Operand::Reg(reg)) {
        return None;
    }

    let mut incoming = PhiIncoming::new();
    for predecessor in predecessors {
        let TrackedValue::Known(value) = flow.blocks[predecessor].output.clone() else {
            return None;
        };
        incoming.insert(function.blocks[predecessor.0].label.clone(), value);
    }
    Some(Inst::Phi { dst: reg, incoming })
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
