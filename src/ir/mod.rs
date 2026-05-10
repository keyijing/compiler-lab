mod core;
mod dataflow;
pub mod error;
mod format;
mod r#gen;

pub use core::{
    Address, BinaryOp, Block, Data, Function, Global, Inst, LoadSource, Mem, Object, Operand,
    PhiIncoming, Program, Section, StoreDest, Terminator, VirtualReg,
};
pub(crate) use dataflow::{AnalysisBlock, AnalysisDataflow, DataflowAnalysis, run_dataflow};
pub use dataflow::{
    BlockDataflow, BlockPosition, ConstState, ConstValue, Dataflow, DataflowState, InstDataflow,
    InstPosition, analyze_block_dataflow, analyze_dataflow, const_operand_value, fold_binary,
};
pub use error::IrError;
pub use format::generate_ir_text;
pub use r#gen::generate_program_with_analysis;

#[cfg(test)]
mod tests;
