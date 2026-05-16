mod core;
mod dataflow;
pub mod error;
mod format;
mod r#gen;

pub use core::{
    Address, BinaryOp, Block, BranchCond, CompareOp, Data, Function, Global, Inst, LoadSource, Mem,
    Object, Operand, PhiIncoming, Program, Section, StoreDest, Terminator, VirtualReg,
};
pub use dataflow::{
    BlockPosition, BlockState, ControlFlowGraph, DataflowAnalysis, FunctionState, InstPosition,
    analyze_dataflow, build_cfg,
};
pub use error::IrError;
pub use format::generate_ir_text;
pub use r#gen::generate_program_with_analysis;

#[cfg(test)]
mod tests;
