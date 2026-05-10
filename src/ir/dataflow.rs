use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::error::IrError;
use crate::ir::{Block, Function, Inst, Operand, VirtualReg};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstPosition(pub usize, pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockPosition(pub usize);

#[derive(Clone, Debug, Default)]
pub struct InstDataflow {
    pub live_before: HashSet<VirtualReg>,
    pub live_after: HashSet<VirtualReg>,
    pub required: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockDataflow {
    pub input: DataflowState,
    pub output: DataflowState,
}

#[derive(Clone, Debug, Default)]
pub struct Dataflow {
    pub blocks: HashMap<BlockPosition, BlockDataflow>,
    pub insts: HashMap<InstPosition, InstDataflow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataflowState {
    pub live: HashSet<VirtualReg>,
    pub required: HashSet<VirtualReg>,
}

#[derive(Clone, Debug)]
struct Cfg {
    predecessors: HashMap<BlockPosition, Vec<BlockPosition>>,
    successors: HashMap<BlockPosition, Vec<BlockPosition>>,
}

pub fn analyze_dataflow(function: &Function) -> Result<Dataflow, IrError> {
    let labels = function.block_labels();
    let cfg = build_cfg(function, &labels)?;
    let mut blocks = block_positions(function)
        .map(|position| (position, BlockDataflow::default()))
        .collect::<HashMap<_, _>>();
    let mut insts = HashMap::new();
    let mut queued = block_positions(function).collect::<HashSet<_>>();
    let mut pending = queued.iter().copied().collect::<VecDeque<_>>();

    while let Some(position) = pending.pop_front() {
        queued.remove(&position);
        let predecessors = cfg.predecessors[&position]
            .iter()
            .map(|predecessor| blocks[predecessor].output.clone())
            .collect::<Vec<_>>();
        let successors = cfg.successors[&position]
            .iter()
            .map(|successor| {
                let mut state = blocks[successor].input.clone();
                state.live.extend(phi_edge_uses(
                    &function.blocks[successor.0].insts,
                    &function.blocks[position.0].label,
                ));
                state
            })
            .collect::<Vec<_>>();
        let (new_block_dataflow, new_inst_dataflow) =
            analyze_block_dataflow(&function.blocks[position.0], predecessors, successors);
        for (inst_index, inst_dataflow) in new_inst_dataflow.into_iter().enumerate() {
            insts.insert(InstPosition(position.0, inst_index), inst_dataflow);
        }

        let block_dataflow = blocks
            .get_mut(&position)
            .expect("dataflow block entry should exist");
        if *block_dataflow == new_block_dataflow {
            continue;
        }
        *block_dataflow = new_block_dataflow;

        for predecessor in &cfg.predecessors[&position] {
            if queued.insert(*predecessor) {
                pending.push_back(*predecessor);
            }
        }
    }

    Ok(Dataflow { blocks, insts })
}

pub fn analyze_block_dataflow(
    block: &Block,
    _predecessors: Vec<DataflowState>,
    successors: Vec<DataflowState>,
) -> (BlockDataflow, Vec<InstDataflow>) {
    let mut output = DataflowState::default();
    for successor in successors {
        output.live.extend(successor.live);
        output.required.extend(successor.required);
    }

    let mut state = output.clone();
    if let Some(terminator) = &block.terminator {
        for reg in terminator.uses() {
            state.live.insert(reg);
            state.required.insert(reg);
        }
    }

    let mut insts = vec![InstDataflow::default(); block.insts.len()];
    for (inst_index, inst) in block.insts.iter().enumerate().rev() {
        let live_after = state.live.clone();
        let defs = inst.defs();
        let uses = inst.uses();
        let required = matches!(
            inst,
            Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. }
        ) || defs.iter().any(|reg| state.required.contains(reg));

        for reg in defs {
            state.live.remove(&reg);
            state.required.remove(&reg);
        }
        if !matches!(inst, Inst::Phi { .. }) {
            state.live.extend(uses.iter().copied());
        }
        if required {
            state.required.extend(uses);
        }

        insts[inst_index] = InstDataflow {
            live_before: state.live.clone(),
            live_after,
            required,
        };
    }

    (
        BlockDataflow {
            input: state,
            output,
        },
        insts,
    )
}

fn build_cfg(function: &Function, labels: &HashMap<&str, usize>) -> Result<Cfg, IrError> {
    let mut predecessors = HashMap::new();
    let mut successors = HashMap::new();
    for position in block_positions(function) {
        predecessors.insert(position, Vec::new());
        successors.insert(position, Vec::new());
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let position = BlockPosition(block_index);
        for successor in block.successor_labels() {
            let Some(successor_index) = labels.get(successor).copied() else {
                return Err(IrError::lowering(
                    format!("unknown successor block `{successor}`"),
                    None,
                ));
            };
            let successor = BlockPosition(successor_index);
            successors
                .get_mut(&position)
                .expect("successor list should exist")
                .push(successor);
            predecessors
                .get_mut(&successor)
                .expect("predecessor list should exist")
                .push(position);
        }
    }

    Ok(Cfg {
        predecessors,
        successors,
    })
}

fn block_positions(function: &Function) -> impl Iterator<Item = BlockPosition> {
    (0..function.blocks.len()).map(BlockPosition)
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
