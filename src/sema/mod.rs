pub mod analyze;
pub mod ast;
pub mod error;
pub mod symbol;
pub mod types;
pub mod visitor;

pub use analyze::{Analyzer, NodeValue, analyze_comp_unit};
pub use ast::{Decl, FuncDef, Node, NodeKind, SeqIter, Var, normalize_comp_unit, seq_iter};
pub use error::{SemanticError, SemanticErrorKind};
pub use symbol::{
    Scope, ScopeId, ScopeKind, StorageClass, Symbol, SymbolId, SymbolKind, SymbolTable,
};
pub use types::{ArrayLength, FunctionType, Type};
pub use visitor::{AstVisitor, default_visit};

#[cfg(test)]
mod tests;
