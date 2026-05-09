use crate::ir::{InstPosition, Program, analyze_required_insts};

pub(super) fn eliminate_dead_code(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let required = analyze_required_insts(function);
        for (block_index, block) in function.blocks.iter_mut().enumerate() {
            let mut inst_index = 0;
            let old_len = block.insts.len();
            block.insts.retain(|_| {
                let keep = required.contains(&InstPosition {
                    block: block_index,
                    inst: inst_index,
                });
                inst_index += 1;
                keep
            });
            changed |= block.insts.len() != old_len;
        }
    }
    changed
}
