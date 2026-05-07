pub mod analyze;
pub mod ast;
pub mod error;
pub mod symbol;
pub mod types;

pub use analyze::{Analysis, Analyzer, Attributes, analyze_normalized_comp_unit};
pub use ast::{
    BinaryExpr, Block, BlockItem, CallExpr, CompUnit, CompUnitItem, Decl, Expr, ExprKind, FuncDecl,
    FuncDef, IfStmt, IndexExpr, InitVal, NodeId, Stmt, StmtKind, UnaryExpr, Var, WhileStmt,
    normalize_comp_unit,
};
pub use error::{SemanticError, SemanticErrorKind};
pub use symbol::{
    Scope, ScopeId, ScopeKind, StorageClass, Symbol, SymbolId, SymbolKind, SymbolTable,
};
pub use types::{ArrayLength, FunctionType, Type};

#[cfg(test)]
mod tests;
