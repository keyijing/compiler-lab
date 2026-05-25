use crate::ir::Program;
use crate::opt::{
    algebraic_simplify, cleanup, constprop, copyprop, cse, dce, induction, licm, mem2reg, phi,
    simplify, verify,
};

pub fn optimize_program(mut program: Program) -> Program {
    loop {
        let mut changed = false;
        changed |= cleanup::remove_unreachable_blocks(&mut program);
        changed |= cleanup::remove_empty_blocks(&mut program);
        changed |= cleanup::simplify_trivial_branches(&mut program);
        changed |= cleanup::merge_linear_blocks(&mut program);
        changed |= mem2reg::promote_memory_to_registers(&mut program);
        changed |= cleanup::split_phi_edges(&mut program);
        changed |= constprop::propagate_constants(&mut program);
        changed |= simplify::simplify_instructions(&mut program);
        changed |= algebraic_simplify::simplify_affine_registers(&mut program);
        changed |= cse::eliminate_common_expressions(&mut program);
        changed |= phi::simplify_phis(&mut program);
        changed |= copyprop::propagate_register_copies(&mut program);
        changed |= licm::hoist_loop_invariant_code(&mut program);
        changed |= induction::reduce_induction_variables(&mut program);
        changed |= cleanup::fold_compare_branches(&mut program);
        changed |= dce::eliminate_dead_code(&mut program);
        changed |= cleanup::remove_unused_objects(&mut program);
        if !changed {
            break;
        }
    }

    verify::verify_program(&program).expect("optimizer produced invalid IR");
    program
}
