pub mod error;
mod r#gen;

pub use error::IrError;
pub use r#gen::{
    generate_koopa_text, generate_koopa_text_from_comp_unit, generate_program,
    generate_program_from_comp_unit, generate_program_with_analysis,
};

#[cfg(test)]
mod tests;
