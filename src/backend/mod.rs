mod asm;
mod emit;
mod error;
mod frame;
mod lir;
mod lower;

pub use asm::{AsmBlock, AsmData, AsmFunction, AsmGlobal, AsmInst, AsmProgram, Reg, Section};
pub use error::BackendError;
pub use lir::{
    Address, BinaryOp, BlockId, LoadSource, LoweredBlock, LoweredData, LoweredFunction,
    LoweredGlobal, LoweredInst, LoweredProgram, Mem, Object, Operand, StoreDest, VirtualReg,
};
pub use lower::{generate_lowered_program, generate_riscv_program, generate_riscv_text};

#[cfg(test)]
mod tests;
