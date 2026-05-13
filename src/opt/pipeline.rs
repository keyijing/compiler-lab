use crate::ir::Program;
use crate::opt::{cleanup, constprop, cse, dce, simplify};

pub fn optimize_program(mut program: Program) -> Program {
    loop {
        let mut changed = false;
        changed |= cleanup::remove_unreachable_blocks(&mut program);
        changed |= cleanup::remove_empty_blocks(&mut program);
        changed |= constprop::propagate_constants(&mut program);
        changed |= simplify::simplify_instructions(&mut program);
        changed |= cse::eliminate_common_expressions(&mut program);
        changed |= dce::eliminate_dead_code(&mut program);
        if !changed {
            break;
        }
    }

    program
}
