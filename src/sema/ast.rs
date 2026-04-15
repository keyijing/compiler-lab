use std::fmt;

use crate::frontend::ast as syntax;
use crate::frontend::ast::{BType, BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::types::{ArrayLength, Type};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompUnit {
    pub items: Vec<CompUnitItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompUnitItem {
    Decl(Decl),
    FuncDef(FuncDef),
}

impl CompUnitItem {
    pub fn span(&self) -> Span {
        match self {
            Self::Decl(decl) => decl.span,
            Self::FuncDef(func) => func.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decl {
    pub var: Var,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDef {
    pub return_type: BType,
    pub name: String,
    pub params: Vec<Var>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Var {
    pub ty: Type,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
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

impl fmt::Display for CompUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut printer = AstPrinter::new(f);
        printer.comp_unit(self)
    }
}

pub fn normalize_comp_unit(unit: &syntax::CompUnit) -> CompUnit {
    CompUnit {
        items: unit
            .items
            .iter()
            .flat_map(normalize_comp_unit_item)
            .collect(),
        span: unit.span,
    }
}

fn normalize_comp_unit_item(item: &syntax::CompUnitItem) -> Vec<CompUnitItem> {
    match item {
        syntax::CompUnitItem::Decl(decl) => normalize_decl(decl)
            .into_iter()
            .map(CompUnitItem::Decl)
            .collect(),
        syntax::CompUnitItem::FuncDef(func) => {
            vec![CompUnitItem::FuncDef(normalize_func_def(func))]
        }
    }
}

fn normalize_decl(decl: &syntax::Decl) -> Vec<Decl> {
    match decl {
        syntax::Decl::Const(decl) => decl
            .defs
            .iter()
            .map(|def| Decl {
                var: normalize_var(decl.btype, &def.declarator, true),
                init: Some(normalize_expr(&def.init)),
                span: def.span,
            })
            .collect(),
        syntax::Decl::Var(decl) => decl
            .defs
            .iter()
            .map(|def| Decl {
                var: normalize_var(decl.btype, &def.declarator, false),
                init: def.init.as_ref().map(normalize_expr),
                span: def.span,
            })
            .collect(),
    }
}

fn normalize_func_def(func: &syntax::FuncDef) -> FuncDef {
    FuncDef {
        return_type: func.return_type,
        name: func.name.clone(),
        params: func.params.iter().map(normalize_param).collect(),
        body: normalize_block(&func.body),
        span: func.span,
    }
}

fn normalize_param(param: &syntax::FuncParam) -> Var {
    Var {
        ty: normalize_type(param.btype, &param.declarator, false),
        name: param.declarator.ident.name.clone(),
        span: param.span,
    }
}

fn normalize_var(btype: BType, declarator: &syntax::Declarator, is_const: bool) -> Var {
    Var {
        ty: normalize_type(btype, declarator, is_const),
        name: declarator.ident.name.clone(),
        span: declarator.span(),
    }
}

fn normalize_type(btype: BType, declarator: &syntax::Declarator, is_const: bool) -> Type {
    declarator.ops.iter().rev().fold(
        Type::from_btype(btype).with_const(is_const),
        |ty, op| match op {
            syntax::DeclaratorOp::Pointer { .. } => Type::Pointer(Box::new(ty)),
            syntax::DeclaratorOp::Array {
                length: Some(length),
                ..
            } => Type::Array {
                element: Box::new(ty),
                length: ArrayLength::Expr(Box::new(normalize_expr(length))),
            },
            syntax::DeclaratorOp::Array { length: None, .. } => Type::Array {
                element: Box::new(ty),
                length: ArrayLength::Omitted,
            },
        },
    )
}

fn normalize_block(block: &syntax::Block) -> Block {
    Block {
        items: block.items.iter().flat_map(normalize_block_item).collect(),
        span: block.span,
    }
}

fn normalize_block_item(item: &syntax::BlockItem) -> Vec<BlockItem> {
    match item {
        syntax::BlockItem::Decl(decl) => normalize_decl(decl)
            .into_iter()
            .map(BlockItem::Decl)
            .collect(),
        syntax::BlockItem::Stmt(stmt) => vec![BlockItem::Stmt(normalize_stmt(stmt))],
    }
}

fn normalize_stmt(stmt: &syntax::Stmt) -> Stmt {
    let kind = match &stmt.kind {
        syntax::StmtKind::Expr(expr) => expr
            .as_ref()
            .map(normalize_expr)
            .map(StmtKind::Expr)
            .unwrap_or(StmtKind::Nop),
        syntax::StmtKind::Block(block) => StmtKind::Block(normalize_block(block)),
        syntax::StmtKind::If {
            condition,
            then_branch,
            else_branch,
        } => StmtKind::If(IfStmt {
            condition: normalize_expr(condition),
            then_branch: Box::new(normalize_stmt(then_branch)),
            else_branch: Box::new(else_branch.as_deref().map(normalize_stmt).unwrap_or(Stmt {
                kind: StmtKind::Nop,
                span: stmt.span,
            })),
        }),
        syntax::StmtKind::While { condition, body } => StmtKind::While(WhileStmt {
            condition: normalize_expr(condition),
            body: Box::new(normalize_stmt(body)),
        }),
        syntax::StmtKind::Break => StmtKind::Break,
        syntax::StmtKind::Continue => StmtKind::Continue,
        syntax::StmtKind::Return(expr) => expr
            .as_ref()
            .map(normalize_expr)
            .map(StmtKind::ReturnValue)
            .unwrap_or(StmtKind::Return),
    };

    Stmt {
        kind,
        span: stmt.span,
    }
}

fn normalize_expr(expr: &syntax::Expr) -> Expr {
    let kind = match &expr.kind {
        syntax::ExprKind::Identifier(name) => ExprKind::Identifier(name.clone()),
        syntax::ExprKind::IntLiteral(value) => ExprKind::IntLiteral(value.clone()),
        syntax::ExprKind::BoolLiteral(value) => ExprKind::BoolLiteral(*value),
        syntax::ExprKind::Unary { op, operand } => ExprKind::Unary(UnaryExpr {
            op: *op,
            operand: Box::new(normalize_expr(operand)),
        }),
        syntax::ExprKind::Binary { op, lhs, rhs } => ExprKind::Binary(BinaryExpr {
            op: *op,
            lhs: Box::new(normalize_expr(lhs)),
            rhs: Box::new(normalize_expr(rhs)),
        }),
        syntax::ExprKind::Call { callee, args } => ExprKind::Call(CallExpr {
            callee: Box::new(normalize_expr(callee)),
            args: args.iter().map(normalize_expr).collect(),
        }),
        syntax::ExprKind::Index { base, index } => ExprKind::Index(IndexExpr {
            base: Box::new(normalize_expr(base)),
            index: Box::new(normalize_expr(index)),
        }),
    };

    Expr {
        kind,
        span: expr.span,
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
            self.expr(init, indent + 2)?;
        }
        Ok(())
    }

    fn func_def(&mut self, func: &FuncDef, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!("FuncDef name={} return={}", func.name, func.return_type),
        )?;
        self.line(indent + 1, "Params")?;
        for param in &func.params {
            self.var(param, "Param", indent + 2)?;
        }
        self.line(indent + 1, "Body")?;
        self.block(&func.body, indent + 2)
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
