mod algebraic_simplify;
mod cleanup;
mod constprop;
mod copyprop;
mod cse;
mod dce;
mod licm;
mod loops;
mod mem2reg;
mod phi;
mod pipeline;
mod simplify;
mod verify;

pub use pipeline::optimize_program;

#[cfg(test)]
mod tests;
