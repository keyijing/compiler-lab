mod cleanup;
mod constprop;
mod cse;
mod dce;
mod mem2reg;
mod pipeline;
mod simplify;

pub use pipeline::optimize_program;

#[cfg(test)]
mod tests;
