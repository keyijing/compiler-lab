use crate::ir::{InstPosition, Program, analyze_dataflow};

pub(super) fn eliminate_dead_code(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let dataflow =
            analyze_dataflow(function).expect("dead code elimination requires a valid CFG");
        let required = dataflow
            .insts
            .iter()
            .filter_map(|(position, dataflow)| dataflow.required.then_some(*position))
            .collect::<std::collections::HashSet<_>>();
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
