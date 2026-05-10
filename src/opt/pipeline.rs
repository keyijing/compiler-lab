use crate::ir::Program;
use crate::opt::{cleanup, constprop, dce};

pub fn optimize_program(mut program: Program) -> Program {
    loop {
        let mut changed = false;
        changed |= cleanup::remove_unreachable_blocks(&mut program);
        changed |= cleanup::remove_empty_blocks(&mut program);
        changed |= constprop::propagate_constants(&mut program);
        changed |= dce::eliminate_dead_code(&mut program);
        if !changed {
            break;
        }
    }

    program
}
