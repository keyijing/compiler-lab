pub mod ast;
pub mod check;
pub mod error;
pub mod symbol;
pub mod types;
pub mod visitor;

pub use ast::{Decl, FuncDef, Node, NodeKind, SeqIter, Var, lower_comp_unit, seq_iter};
pub use check::{Checker, NodeValue, analyze_comp_unit};
pub use error::{SemanticError, SemanticErrorKind};
pub use symbol::{
    Scope, ScopeId, ScopeKind, StorageClass, Symbol, SymbolId, SymbolKind, SymbolTable,
};
pub use types::{ArrayLength, FunctionType, Type};
pub use visitor::{AstVisitor, default_visit};

#[cfg(test)]
mod tests;
