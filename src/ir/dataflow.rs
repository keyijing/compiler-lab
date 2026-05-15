use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::error::IrError;
use crate::ir::{Block, Function};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstPosition(pub usize, pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockPosition(pub usize);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockState<State> {
    pub input: State,
    pub output: State,
}

#[derive(Clone, Debug, Default)]
pub struct FunctionState<State, Inst> {
    pub blocks: HashMap<BlockPosition, BlockState<State>>,
    pub insts: HashMap<InstPosition, Inst>,
}

pub trait DataflowAnalysis {
    type State: Clone + Default + PartialEq + Eq;
    type Inst: Clone + Default;

    fn entry_state(&mut self, _function: &Function) -> Self::State {
        Self::State::default()
    }

    fn predecessor_state(
        &mut self,
        _function: &Function,
        _block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        blocks[&predecessor].output.clone()
    }

    fn successor_state(
        &mut self,
        _function: &Function,
        _block: BlockPosition,
        successor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        blocks[&successor].input.clone()
    }

    fn merge_predecessors(
        &mut self,
        _block: &Block,
        _predecessors: Vec<Self::State>,
    ) -> Self::State {
        Self::State::default()
    }

    fn merge_successors(&mut self, _block: &Block, _successors: Vec<Self::State>) -> Self::State {
        Self::State::default()
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>);
}

pub fn analyze_dataflow<A: DataflowAnalysis>(
    function: &Function,
    analysis: &mut A,
) -> Result<FunctionState<A::State, A::Inst>, IrError> {
    let cfg = build_cfg(function)?;
    let mut blocks = block_positions(function)
        .map(|position| (position, BlockState::default()))
        .collect::<HashMap<_, _>>();
    let mut insts = HashMap::new();
    let mut queued = block_positions(function).collect::<HashSet<_>>();
    let mut pending = queued.iter().copied().collect::<VecDeque<_>>();

    while let Some(position) = pending.pop_front() {
        queued.remove(&position);
        let mut predecessors = Vec::new();
        for predecessor in &cfg.predecessors[&position] {
            predecessors.push(analysis.predecessor_state(
                function,
                position,
                *predecessor,
                &blocks,
            ));
        }
        if position.0 == 0 {
            predecessors.push(analysis.entry_state(function));
        }

        let mut successors = Vec::new();
        for successor in &cfg.successors[&position] {
            successors.push(analysis.successor_state(function, position, *successor, &blocks));
        }
        let block = &function.blocks[position.0];
        let input = analysis.merge_predecessors(block, predecessors);
        let output = analysis.merge_successors(block, successors);
        let (new_block_dataflow, new_inst_dataflow) = analysis.analyze_block(block, input, output);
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
        for successor in &cfg.successors[&position] {
            if queued.insert(*successor) {
                pending.push_back(*successor);
            }
        }
    }

    Ok(FunctionState { blocks, insts })
}

#[derive(Clone, Debug)]
pub struct ControlFlowGraph {
    pub predecessors: HashMap<BlockPosition, Vec<BlockPosition>>,
    pub successors: HashMap<BlockPosition, Vec<BlockPosition>>,
}

pub fn build_cfg(function: &Function) -> Result<ControlFlowGraph, IrError> {
    let labels = function.block_labels();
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

    Ok(ControlFlowGraph {
        predecessors,
        successors,
    })
}

fn block_positions(function: &Function) -> impl Iterator<Item = BlockPosition> {
    (0..function.blocks.len()).map(BlockPosition)
}
