mod asm;
mod emit;
mod error;
mod frame;
mod lower;
mod peephole;
mod regalloc;

pub use asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg, Section};
pub use error::BackendError;
pub use lower::{generate_allocated_program, generate_riscv_program, generate_riscv_text};
pub use regalloc::{AllocatedProgram, FunctionAllocation, RegLocation};

#[cfg(test)]
mod tests;
