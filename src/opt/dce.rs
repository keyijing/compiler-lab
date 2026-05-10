use std::collections::HashSet;

use crate::ir::{
    Block, BlockState, DataflowAnalysis, Inst, InstPosition, Program, VirtualReg, analyze_dataflow,
};

pub(super) fn eliminate_dead_code(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let dataflow = analyze_dataflow(function, RequiredAnalysis)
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

type RequiredRegs = HashSet<VirtualReg>;

struct RequiredAnalysis;

impl DataflowAnalysis for RequiredAnalysis {
    type State = RequiredRegs;
    type Inst = bool;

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
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut state = output.clone();
        if let Some(terminator) = &block.terminator {
            state.extend(terminator.uses());
        }

        let mut insts = vec![false; block.insts.len()];
        for (inst_index, inst) in block.insts.iter().enumerate().rev() {
            let defs = inst.defs();
            let uses = inst.uses();
            let required = matches!(
                inst,
                Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. }
            ) || defs.iter().any(|reg| state.contains(reg));

            for reg in defs {
                state.remove(&reg);
            }
            if required {
                state.extend(uses);
            }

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
