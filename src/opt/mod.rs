mod cleanup;
mod dce;
mod pipeline;

pub use pipeline::optimize_program;

#[cfg(test)]
mod tests;
