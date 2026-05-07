use std::fmt;

use crate::frontend::ast as syntax;
use crate::frontend::ast::{BType, BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::types::{ArrayLength, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompUnit {
    pub id: NodeId,
    pub items: Vec<CompUnitItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompUnitItem {
    Decl(Decl),
    FuncDecl(FuncDecl),
    FuncDef(FuncDef),
}

impl CompUnitItem {
    pub fn span(&self) -> Span {
        match self {
            Self::Decl(decl) => decl.span,
            Self::FuncDecl(func) => func.span,
            Self::FuncDef(func) => func.span(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decl {
    pub id: NodeId,
    pub var: Var,
    pub init: Option<InitVal>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDef {
    pub decl: FuncDecl,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDecl {
    pub id: NodeId,
    pub return_type: BType,
    pub name: String,
    pub params: Vec<Var>,
    pub span: Span,
}

impl FuncDef {
    pub fn span(&self) -> Span {
        Span {
            start: self.decl.span.start,
            end: self.body.span.end,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Var {
    pub id: NodeId,
    pub ty: Type,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: NodeId,
    pub items: Vec<BlockItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockItem {
    Decl(Decl),
    Stmt(Stmt),
}

impl BlockItem {
    pub fn span(&self) -> Span {
        match self {
            Self::Decl(decl) => decl.span,
            Self::Stmt(stmt) => stmt.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub id: NodeId,
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    Nop,
    Expr(Expr),
    Block(Block),
    If(IfStmt),
    While(WhileStmt),
    Break,
    Continue,
    Return,
    ReturnValue(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfStmt {
    pub condition: Expr,
    pub then_branch: Box<Stmt>,
    pub else_branch: Box<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhileStmt {
    pub condition: Expr,
    pub body: Box<Stmt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub id: NodeId,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Identifier(String),
    IntLiteral(String),
    BoolLiteral(bool),
    Unary(UnaryExpr),
    Binary(BinaryExpr),
    Call(CallExpr),
    Index(IndexExpr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryExpr {
    pub op: BinaryOp,
    pub lhs: Box<Expr>,
    pub rhs: Box<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallExpr {
    pub callee: Box<Expr>,
    pub args: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexExpr {
    pub base: Box<Expr>,
    pub index: Box<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitVal {
    Expr(Expr),
    List { items: Vec<InitVal>, span: Span },
}

impl InitVal {
    pub fn span(&self) -> Span {
        match self {
            Self::Expr(expr) => expr.span,
            Self::List { span, .. } => *span,
        }
    }
}

impl fmt::Display for CompUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut printer = AstPrinter::new(f);
        printer.comp_unit(self)
    }
}

pub fn normalize_comp_unit(unit: &syntax::CompUnit) -> CompUnit {
    Normalizer::new().normalize_comp_unit(unit)
}

struct Normalizer {
    next_node_id: u32,
}

impl Normalizer {
    fn new() -> Self {
        Self { next_node_id: 0 }
    }

    fn alloc_id(&mut self) -> NodeId {
        let id = NodeId(self.next_node_id);
        self.next_node_id += 1;
        id
    }

    fn normalize_comp_unit(&mut self, unit: &syntax::CompUnit) -> CompUnit {
        CompUnit {
            id: self.alloc_id(),
            items: unit
                .items
                .iter()
                .flat_map(|item| self.normalize_comp_unit_item(item))
                .collect(),
            span: unit.span,
        }
    }

    fn normalize_comp_unit_item(&mut self, item: &syntax::CompUnitItem) -> Vec<CompUnitItem> {
        match item {
            syntax::CompUnitItem::Decl(decl) => self
                .normalize_decl(decl)
                .into_iter()
                .map(CompUnitItem::Decl)
                .collect(),
            syntax::CompUnitItem::FuncDef(func) => {
                vec![CompUnitItem::FuncDef(self.normalize_func_def(func))]
            }
            syntax::CompUnitItem::FuncDecl(func) => {
                vec![CompUnitItem::FuncDecl(self.normalize_func_decl(func))]
            }
        }
    }

    fn normalize_decl(&mut self, decl: &syntax::Decl) -> Vec<Decl> {
        match decl {
            syntax::Decl::Const(decl) => decl
                .defs
                .iter()
                .map(|def| Decl {
                    id: self.alloc_id(),
                    var: self.normalize_var(decl.btype, &def.declarator, true),
                    init: Some(self.normalize_init_val(&def.init)),
                    span: def.span,
                })
                .collect(),
            syntax::Decl::Var(decl) => decl
                .defs
                .iter()
                .map(|def| Decl {
                    id: self.alloc_id(),
                    var: self.normalize_var(decl.btype, &def.declarator, false),
                    init: def.init.as_ref().map(|init| self.normalize_init_val(init)),
                    span: def.span,
                })
                .collect(),
        }
    }

    fn normalize_func_def(&mut self, func: &syntax::FuncDef) -> FuncDef {
        FuncDef {
            decl: self.normalize_func_decl(&func.decl),
            body: self.normalize_block(&func.body),
        }
    }

    fn normalize_func_decl(&mut self, func: &syntax::FuncDecl) -> FuncDecl {
        FuncDecl {
            id: self.alloc_id(),
            return_type: func.return_type,
            name: func.name.clone(),
            params: func
                .params
                .iter()
                .map(|param| self.normalize_param(param))
                .collect(),
            span: func.span,
        }
    }

    fn normalize_param(&mut self, param: &syntax::FuncParam) -> Var {
        Var {
            id: self.alloc_id(),
            ty: self.normalize_type(param.btype, &param.declarator, false),
            name: param.declarator.ident.name.clone(),
            span: param.span,
        }
    }

    fn normalize_var(
        &mut self,
        btype: BType,
        declarator: &syntax::Declarator,
        is_const: bool,
    ) -> Var {
        Var {
            id: self.alloc_id(),
            ty: self.normalize_type(btype, declarator, is_const),
            name: declarator.ident.name.clone(),
            span: declarator.span(),
        }
    }

    fn normalize_type(
        &mut self,
        btype: BType,
        declarator: &syntax::Declarator,
        is_const: bool,
    ) -> Type {
        declarator
            .ops
            .iter()
            .rev()
            .fold(
                Type::from_btype(btype).with_const(is_const),
                |ty, op| match op {
                    syntax::DeclaratorOp::Pointer { .. } => Type::Pointer(Box::new(ty)),
                    syntax::DeclaratorOp::Array {
                        length: Some(length),
                        ..
                    } => Type::Array {
                        element: Box::new(ty),
                        length: ArrayLength::Expr(Box::new(self.normalize_expr(length))),
                    },
                    syntax::DeclaratorOp::Array { length: None, .. } => Type::Array {
                        element: Box::new(ty),
                        length: ArrayLength::Omitted,
                    },
                },
            )
    }

    fn normalize_block(&mut self, block: &syntax::Block) -> Block {
        Block {
            id: self.alloc_id(),
            items: block
                .items
                .iter()
                .flat_map(|item| self.normalize_block_item(item))
                .collect(),
            span: block.span,
        }
    }

    fn normalize_block_item(&mut self, item: &syntax::BlockItem) -> Vec<BlockItem> {
        match item {
            syntax::BlockItem::Decl(decl) => self
                .normalize_decl(decl)
                .into_iter()
                .map(BlockItem::Decl)
                .collect(),
            syntax::BlockItem::Stmt(stmt) => vec![BlockItem::Stmt(self.normalize_stmt(stmt))],
        }
    }

    fn normalize_stmt(&mut self, stmt: &syntax::Stmt) -> Stmt {
        let kind = match &stmt.kind {
            syntax::StmtKind::Expr(expr) => expr
                .as_ref()
                .map(|expr| self.normalize_expr(expr))
                .map(StmtKind::Expr)
                .unwrap_or(StmtKind::Nop),
            syntax::StmtKind::Block(block) => StmtKind::Block(self.normalize_block(block)),
            syntax::StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => StmtKind::If(IfStmt {
                condition: self.normalize_expr(condition),
                then_branch: Box::new(self.normalize_stmt(then_branch)),
                else_branch: Box::new(
                    else_branch
                        .as_deref()
                        .map(|stmt| self.normalize_stmt(stmt))
                        .unwrap_or(Stmt {
                            id: self.alloc_id(),
                            kind: StmtKind::Nop,
                            span: stmt.span,
                        }),
                ),
            }),
            syntax::StmtKind::While { condition, body } => StmtKind::While(WhileStmt {
                condition: self.normalize_expr(condition),
                body: Box::new(self.normalize_stmt(body)),
            }),
            syntax::StmtKind::Break => StmtKind::Break,
            syntax::StmtKind::Continue => StmtKind::Continue,
            syntax::StmtKind::Return(expr) => expr
                .as_ref()
                .map(|expr| self.normalize_expr(expr))
                .map(StmtKind::ReturnValue)
                .unwrap_or(StmtKind::Return),
        };

        Stmt {
            id: self.alloc_id(),
            kind,
            span: stmt.span,
        }
    }

    fn normalize_expr(&mut self, expr: &syntax::Expr) -> Expr {
        let kind = match &expr.kind {
            syntax::ExprKind::Identifier(name) => ExprKind::Identifier(name.clone()),
            syntax::ExprKind::IntLiteral(value) => ExprKind::IntLiteral(value.clone()),
            syntax::ExprKind::BoolLiteral(value) => ExprKind::BoolLiteral(*value),
            syntax::ExprKind::Unary { op, operand } => ExprKind::Unary(UnaryExpr {
                op: *op,
                operand: Box::new(self.normalize_expr(operand)),
            }),
            syntax::ExprKind::Binary { op, lhs, rhs } => ExprKind::Binary(BinaryExpr {
                op: *op,
                lhs: Box::new(self.normalize_expr(lhs)),
                rhs: Box::new(self.normalize_expr(rhs)),
            }),
            syntax::ExprKind::Call { callee, args } => ExprKind::Call(CallExpr {
                callee: Box::new(self.normalize_expr(callee)),
                args: args.iter().map(|arg| self.normalize_expr(arg)).collect(),
            }),
            syntax::ExprKind::Index { base, index } => ExprKind::Index(IndexExpr {
                base: Box::new(self.normalize_expr(base)),
                index: Box::new(self.normalize_expr(index)),
            }),
        };

        Expr {
            id: self.alloc_id(),
            kind,
            span: expr.span,
        }
    }

    fn normalize_init_val(&mut self, init: &syntax::InitVal) -> InitVal {
        match init {
            syntax::InitVal::Expr(expr) => InitVal::Expr(self.normalize_expr(expr)),
            syntax::InitVal::List { items, span } => InitVal::List {
                items: items
                    .iter()
                    .map(|item| self.normalize_init_val(item))
                    .collect(),
                span: *span,
            },
        }
    }
}

struct AstPrinter<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
}

impl<'a, 'b> AstPrinter<'a, 'b> {
    fn new(f: &'a mut fmt::Formatter<'b>) -> Self {
        Self { f }
    }

    fn line(&mut self, indent: usize, text: impl fmt::Display) -> fmt::Result {
        for _ in 0..indent {
            write!(self.f, "  ")?;
        }
        writeln!(self.f, "{text}")
    }

    fn comp_unit(&mut self, unit: &CompUnit) -> fmt::Result {
        self.line(0, "CompUnit")?;
        for item in &unit.items {
            self.comp_unit_item(item, 1)?;
        }
        Ok(())
    }

    fn comp_unit_item(&mut self, item: &CompUnitItem, indent: usize) -> fmt::Result {
        match item {
            CompUnitItem::Decl(decl) => self.decl(decl, indent),
            CompUnitItem::FuncDecl(func) => self.func_decl(func, indent),
            CompUnitItem::FuncDef(func) => self.func_def(func, indent),
        }
    }

    fn decl(&mut self, decl: &Decl, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!("Decl name={} type={}", decl.var.name, decl.var.ty),
        )?;
        if let Some(init) = &decl.init {
            self.line(indent + 1, "Init")?;
            self.init_val(init, indent + 2)?;
        }
        Ok(())
    }

    fn init_val(&mut self, init: &InitVal, indent: usize) -> fmt::Result {
        match init {
            InitVal::Expr(expr) => self.expr(expr, indent),
            InitVal::List { items, .. } => {
                self.line(indent, "InitList")?;
                for item in items {
                    self.init_val(item, indent + 1)?;
                }
                Ok(())
            }
        }
    }

    fn func_def(&mut self, func: &FuncDef, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!(
                "FuncDef name={} return={}",
                func.decl.name, func.decl.return_type
            ),
        )?;
        self.line(indent + 1, "Params")?;
        for param in &func.decl.params {
            self.var(param, "Param", indent + 2)?;
        }
        self.line(indent + 1, "Body")?;
        self.block(&func.body, indent + 2)
    }

    fn func_decl(&mut self, func: &FuncDecl, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!("FuncDecl name={} return={}", func.name, func.return_type),
        )?;
        self.line(indent + 1, "Params")?;
        for param in &func.params {
            self.var(param, "Param", indent + 2)?;
        }
        Ok(())
    }

    fn var(&mut self, var: &Var, label: &str, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!("{label} name={} type={}", var.name, var.ty),
        )
    }

    fn block(&mut self, block: &Block, indent: usize) -> fmt::Result {
        self.line(indent, "Block")?;
        for item in &block.items {
            self.block_item(item, indent + 1)?;
        }
        Ok(())
    }

    fn block_item(&mut self, item: &BlockItem, indent: usize) -> fmt::Result {
        match item {
            BlockItem::Decl(decl) => self.decl(decl, indent),
            BlockItem::Stmt(stmt) => self.stmt(stmt, indent),
        }
    }

    fn stmt(&mut self, stmt: &Stmt, indent: usize) -> fmt::Result {
        match &stmt.kind {
            StmtKind::Nop => self.line(indent, "Nop"),
            StmtKind::Expr(expr) => {
                self.line(indent, "ExprStmt")?;
                self.expr(expr, indent + 1)
            }
            StmtKind::Block(block) => {
                self.line(indent, "BlockStmt")?;
                self.block(block, indent + 1)
            }
            StmtKind::If(if_stmt) => {
                self.line(indent, "If")?;
                self.line(indent + 1, "Condition")?;
                self.expr(&if_stmt.condition, indent + 2)?;
                self.line(indent + 1, "Then")?;
                self.stmt(&if_stmt.then_branch, indent + 2)?;
                self.line(indent + 1, "Else")?;
                self.stmt(&if_stmt.else_branch, indent + 2)
            }
            StmtKind::While(while_stmt) => {
                self.line(indent, "While")?;
                self.line(indent + 1, "Condition")?;
                self.expr(&while_stmt.condition, indent + 2)?;
                self.line(indent + 1, "Body")?;
                self.stmt(&while_stmt.body, indent + 2)
            }
            StmtKind::Break => self.line(indent, "Break"),
            StmtKind::Continue => self.line(indent, "Continue"),
            StmtKind::Return => self.line(indent, "Return void"),
            StmtKind::ReturnValue(expr) => {
                self.line(indent, "Return")?;
                self.expr(expr, indent + 1)
            }
        }
    }

    fn expr(&mut self, expr: &Expr, indent: usize) -> fmt::Result {
        match &expr.kind {
            ExprKind::Identifier(name) => self.line(indent, format_args!("Identifier name={name}")),
            ExprKind::IntLiteral(value) => {
                self.line(indent, format_args!("IntLiteral value={value}"))
            }
            ExprKind::BoolLiteral(value) => {
                self.line(indent, format_args!("BoolLiteral value={value}"))
            }
            ExprKind::Unary(unary) => {
                self.line(indent, format_args!("UnaryExpr op=`{}`", unary.op))?;
                self.expr(&unary.operand, indent + 1)
            }
            ExprKind::Binary(binary) => {
                self.line(indent, format_args!("BinaryExpr op=`{}`", binary.op))?;
                self.expr(&binary.lhs, indent + 1)?;
                self.expr(&binary.rhs, indent + 1)
            }
            ExprKind::Call(call) => {
                self.line(indent, "CallExpr")?;
                self.line(indent + 1, "Callee")?;
                self.expr(&call.callee, indent + 2)?;
                self.line(indent + 1, "Args")?;
                for arg in &call.args {
                    self.expr(arg, indent + 2)?;
                }
                Ok(())
            }
            ExprKind::Index(index) => {
                self.line(indent, "IndexExpr")?;
                self.line(indent + 1, "Base")?;
                self.expr(&index.base, indent + 2)?;
                self.line(indent + 1, "Index")?;
                self.expr(&index.index, indent + 2)
            }
        }
    }
}
