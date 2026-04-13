use std::collections::HashMap;

use crate::frontend::token::Span;
use crate::sema::ast::{Decl, FuncDef, NodeKind, Param};
use crate::sema::{FunctionType, SemanticError, SemanticErrorKind, Type};

pub type SymbolId = usize;
pub type ScopeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Variable,
    Constant,
    Function,
    Parameter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageClass {
    Global,
    Local,
    Parameter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScopeKind {
    Global,
    Function { function: SymbolId },
    Block,
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub parent: Option<ScopeId>,
    pub depth: usize,
    pub kind: ScopeKind,
    pub symbols: HashMap<String, SymbolId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub ty: Type,
    pub scope: ScopeId,
    pub storage_class: StorageClass,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ResolvedSymbol {
    pub id: SymbolId,
    pub symbol: Symbol,
}

#[derive(Debug, Clone)]
struct FunctionContext {
    return_type: Type,
}

#[derive(Debug, Clone)]
pub struct SymbolTable {
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    current_scope: ScopeId,
    current_function: Option<FunctionContext>,
}

impl Default for SymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SymbolTable {
    pub(crate) fn new() -> Self {
        Self {
            scopes: vec![Scope {
                parent: None,
                depth: 0,
                kind: ScopeKind::Global,
                symbols: HashMap::new(),
            }],
            symbols: Vec::new(),
            current_scope: 0,
            current_function: None,
        }
    }

    pub(crate) fn enter_block_scope(&mut self) {
        self.enter_scope(ScopeKind::Block);
    }

    pub(crate) fn leave_block_scope(&mut self) {
        self.leave_scope();
    }

    pub(crate) fn declare_function(&mut self, func: &FuncDef) -> Result<SymbolId, SemanticError> {
        let signature = FunctionType {
            return_type: Box::new(Type::from_btype(func.return_type)),
            params: func
                .params
                .iter()
                .map(|param| match &param.kind {
                    NodeKind::Param(param) => Type::from_btype(param.btype),
                    _ => panic!("function parameter list must contain only parameter nodes"),
                })
                .collect(),
        };

        self.declare_symbol(
            func.name.clone(),
            SymbolKind::Function,
            Type::Function(signature),
            func.span,
            StorageClass::Global,
        )
    }

    pub(crate) fn enter_function_scope(&mut self, func: &FuncDef) {
        let function = self
            .lookup_symbol(&func.name)
            .expect("function must be declared before checking its body");
        let previous = self.current_function.replace(FunctionContext {
            return_type: Type::from_btype(func.return_type),
        });
        assert!(
            previous.is_none(),
            "nested function scopes are not supported"
        );
        self.enter_scope(ScopeKind::Function { function });
    }

    pub(crate) fn leave_function_scope(&mut self) {
        self.leave_scope();
        self.current_function = None;
    }

    pub(crate) fn current_function_return_type(&self) -> Option<&Type> {
        self.current_function
            .as_ref()
            .map(|function| &function.return_type)
    }

    pub(crate) fn declare_decl(&mut self, decl: &Decl) -> Result<SymbolId, SemanticError> {
        self.declare_symbol(
            decl.name.clone(),
            if decl.mutable {
                SymbolKind::Variable
            } else {
                SymbolKind::Constant
            },
            Type::from_btype(decl.btype).with_const(!decl.mutable),
            decl.span,
            if self.current_function.is_none() {
                StorageClass::Global
            } else {
                StorageClass::Local
            },
        )
    }

    pub(crate) fn declare_param(&mut self, param: &Param) -> Result<SymbolId, SemanticError> {
        self.declare_symbol(
            param.name.clone(),
            SymbolKind::Parameter,
            Type::from_btype(param.btype),
            param.span,
            StorageClass::Parameter,
        )
    }

    pub(crate) fn resolve_symbol(
        &self,
        name: &str,
        span: Span,
    ) -> Result<ResolvedSymbol, SemanticError> {
        let id = self.lookup_symbol(name).ok_or_else(|| SemanticError {
            kind: SemanticErrorKind::UndefinedSymbol {
                name: name.to_string(),
            },
            span,
        })?;
        Ok(ResolvedSymbol {
            id,
            symbol: self.symbols[id].clone(),
        })
    }

    fn enter_scope(&mut self, kind: ScopeKind) {
        let parent = self.current_scope;
        let depth = self.scopes[parent].depth + 1;
        let scope_id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(parent),
            depth,
            kind,
            symbols: HashMap::new(),
        });
        self.current_scope = scope_id;
    }

    fn leave_scope(&mut self) {
        let parent = self.scopes[self.current_scope]
            .parent
            .expect("cannot leave global scope");
        self.current_scope = parent;
    }

    fn declare_symbol(
        &mut self,
        name: String,
        kind: SymbolKind,
        ty: Type,
        span: Span,
        storage_class: StorageClass,
    ) -> Result<SymbolId, SemanticError> {
        let scope_id = self.current_scope;
        if let Some(previous) = self.scopes[scope_id].symbols.get(&name).copied() {
            let previous_span = self.symbols[previous].span;
            return Err(SemanticError {
                kind: SemanticErrorKind::DuplicateSymbol {
                    name,
                    previous_span,
                },
                span,
            });
        }

        let symbol_id = self.symbols.len();
        self.symbols.push(Symbol {
            name: name.clone(),
            kind,
            ty,
            scope: scope_id,
            storage_class,
            span,
        });
        self.scopes[scope_id].symbols.insert(name, symbol_id);

        Ok(symbol_id)
    }

    fn lookup_symbol(&self, name: &str) -> Option<SymbolId> {
        let mut scope_id = Some(self.current_scope);

        while let Some(current) = scope_id {
            if let Some(symbol_id) = self.scopes[current].symbols.get(name).copied() {
                return Some(symbol_id);
            }
            scope_id = self.scopes[current].parent;
        }

        None
    }
}
