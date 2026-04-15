pub mod error;
mod r#gen;

pub use error::IrError;
pub use r#gen::{generate_koopa_text, generate_program_with_analysis};

#[cfg(test)]
mod tests;
