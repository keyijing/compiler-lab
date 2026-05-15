use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, Block, BlockPosition, BlockState, DataflowAnalysis, Function, Inst, InstPosition,
    LoadSource, Object, Operand, Program, VirtualReg, analyze_dataflow,
};

pub(super) fn eliminate_dead_code(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let mut analysis = RequiredAnalysis {
            objects: function.objects.iter().cloned().collect(),
        };
        let dataflow = analyze_dataflow(function, &mut analysis)
            .expect("dead code elimination requires a valid CFG");
        let required = dataflow
            .insts
            .iter()
            .filter_map(|(position, required)| required.then_some(*position))
            .collect::<HashSet<_>>();
        for (block_index, block) in function.blocks.iter_mut().enumerate() {
            let mut inst_index = 0;
            let old_len = block.insts.len();
            block.insts.retain(|_| {
                let keep = required.contains(&InstPosition(block_index, inst_index));
                inst_index += 1;
                keep
            });
            changed |= block.insts.len() != old_len;
        }
    }
    changed
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RequiredState {
    regs: HashSet<VirtualReg>,
    objects: HashSet<Object>,
    edge_regs: HashMap<String, HashSet<VirtualReg>>,
}

struct RequiredAnalysis {
    objects: HashSet<Object>,
}

impl DataflowAnalysis for RequiredAnalysis {
    type State = RequiredState;
    type Inst = bool;

    fn successor_state(
        &mut self,
        function: &Function,
        block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        let mut state = blocks[&successor].input.clone();
        let block_label = &function.blocks[block.0].label;
        if let Some(edge_regs) = state.edge_regs.remove(block_label) {
            state.regs.extend(edge_regs);
        }
        state.edge_regs.clear();
        state
    }

    fn merge_successors(&mut self, _block: &Block, successors: Vec<Self::State>) -> Self::State {
        successors
            .into_iter()
            .fold(RequiredState::default(), |mut merged, state| {
                merged.regs.extend(state.regs);
                merged.objects.extend(state.objects);
                for (pred, regs) in state.edge_regs {
                    merged.edge_regs.entry(pred).or_default().extend(regs);
                }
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
            state.regs.extend(terminator.uses());
        }

        let mut insts = vec![false; block.insts.len()];
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let required = transfer_required_inst(inst, &mut state, &self.objects);

            insts[inst_index] = required;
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

fn transfer_required_inst(
    inst: &Inst,
    state: &mut RequiredState,
    function_objects: &HashSet<Object>,
) -> bool {
    match inst {
        Inst::Load { dst, src } => {
            let required = state.regs.remove(dst);
            if required {
                state.regs.extend(inst.uses());
                if let LoadSource::Address(Address::Object(object)) = src {
                    state.objects.insert(object.clone());
                }
            }
            required
        }
        Inst::Store { dst, src } => match dst {
            Address::Object(object) => {
                let required = state.objects.remove(object);
                if required {
                    if let Operand::Reg(reg) = src {
                        state.regs.insert(*reg);
                    }
                }
                required
            }
            Address::Mem(_) | Address::Global(_) => {
                state.regs.extend(inst.uses());
                true
            }
        },
        Inst::Zero { dst, .. } => match dst {
            Address::Object(object) => state.objects.remove(object),
            Address::Mem(_) | Address::Global(_) => {
                state.regs.extend(inst.uses());
                true
            }
        },
        Inst::Call { dst, .. } => {
            if let Some(dst) = dst {
                state.regs.remove(dst);
            }
            state.regs.extend(inst.uses());
            state.objects.extend(function_objects.iter().cloned());
            true
        }
        Inst::Phi { dst, incoming } => {
            let required = state.regs.remove(dst);
            if required {
                for (pred, value) in incoming {
                    if let Operand::Reg(reg) = value {
                        state
                            .edge_regs
                            .entry(pred.clone())
                            .or_default()
                            .insert(*reg);
                    }
                }
            }
            required
        }
        Inst::AddrOf { dst, src } => {
            let required = state.regs.remove(dst);
            if required {
                state.objects.insert(src.clone());
            }
            required
        }
        Inst::Move { dst, .. } | Inst::Binary { dst, .. } => {
            let required = state.regs.remove(dst);
            if required {
                state.regs.extend(inst.uses());
            }
            required
        }
    }
}
