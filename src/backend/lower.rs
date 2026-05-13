use crate::backend::emit::emit_asm_program;
use crate::backend::error::BackendError;
use crate::backend::peephole::optimize_asm_program;
use crate::backend::regalloc::{AllocatedProgram, allocate_program};
use crate::ir::Program;

pub fn generate_allocated_program(program: &Program) -> Result<AllocatedProgram, BackendError> {
    allocate_program(program)
}

pub fn generate_riscv_program(
    program: &Program,
) -> Result<crate::backend::asm::AsmProgram, BackendError> {
    let allocated = generate_allocated_program(program)?;
    Ok(optimize_asm_program(emit_asm_program(program, &allocated)?))
}

pub fn generate_riscv_text(program: &Program) -> Result<String, BackendError> {
    generate_riscv_program(program)?
        .to_text()
        .map_err(BackendError::from)
}
