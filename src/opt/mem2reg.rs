use std::collections::HashMap;

use crate::ir::{
    Address, Block, BlockPosition, BlockState, ControlFlowGraph, DataflowAnalysis, Function,
    FunctionState, Inst, InstPosition, LoadSource, Object, Operand, PhiIncoming, Program,
    VirtualReg, analyze_dataflow, build_cfg,
};

pub(super) fn promote_memory_to_registers(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let promotable = promotable_objects(function);
        if promotable.is_empty() {
            continue;
        }

        let cfg = build_cfg(function).expect("mem2reg requires a valid CFG");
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
    analyze_dataflow(function, &mut analysis).expect("mem2reg dataflow requires a valid CFG")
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
        if let Some(phi) = block_phi_inst(function, cfg, phi_regs, flow, block_position) {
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

fn block_phi_inst(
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

fn assign_operand(dst: VirtualReg, src: Operand) -> Inst {
    match src {
        Operand::Reg(src) => Inst::Move { dst, src },
        Operand::Imm(value) => Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        },
    }
}
