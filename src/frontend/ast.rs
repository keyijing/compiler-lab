use std::fmt;

use crate::frontend::token::{SourcePos, Span, TokenKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BTypeKind {
    Int,
    Bool,
    Void,
}

impl BTypeKind {
    pub fn lexeme(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Void => "void",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BType {
    pub kind: BTypeKind,
    pub span: Span,
}

impl BType {
    pub fn lexeme(self) -> &'static str {
        self.kind.lexeme()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CompUnit {
    pub items: Vec<CompUnitItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CompUnitItem {
    Decl(Decl),
    FuncDef(FuncDef),
}

impl CompUnitItem {
    pub fn span(&self) -> &Span {
        match self {
            Self::Decl(decl) => decl.span(),
            Self::FuncDef(func) => &func.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Decl {
    Const(ConstDecl),
    Var(VarDecl),
}

impl Decl {
    pub fn span(&self) -> &Span {
        match self {
            Self::Const(decl) => &decl.span,
            Self::Var(decl) => &decl.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstDecl {
    pub btype: BType,
    pub defs: Vec<ConstDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstDef {
    pub declarator: Declarator,
    pub init: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarDecl {
    pub btype: BType,
    pub defs: Vec<VarDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarDef {
    pub declarator: Declarator,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Declarator {
    pub ident: Ident,
    pub ops: Vec<DeclaratorOp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DeclaratorOp {
    Pointer {
        start: SourcePos,
    },
    Array {
        length: Option<Expr>,
        end: SourcePos,
    },
}

impl Declarator {
    pub fn span(&self) -> Span {
        let mut span = self.ident.span;
        for op in self.ops.iter() {
            match op {
                DeclaratorOp::Pointer { start } => span.start = *start,
                DeclaratorOp::Array { end, .. } => span.end = *end,
            }
        }
        span
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncDef {
    pub return_type: BType,
    pub name: String,
    pub params: Vec<FuncParam>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncParam {
    pub btype: BType,
    pub declarator: Declarator,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Block {
    pub items: Vec<BlockItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BlockItem {
    Decl(Decl),
    Stmt(Stmt),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StmtKind {
    Expr(Option<Expr>),
    Block(Block),
    If {
        condition: Expr,
        then_branch: Box<Stmt>,
        else_branch: Option<Box<Stmt>>,
    },
    While {
        condition: Expr,
        body: Box<Stmt>,
    },
    Break,
    Continue,
    Return(Option<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExprKind {
    Identifier(String),
    IntLiteral(String),
    BoolLiteral(bool),
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    Positive,
    Negative,
    Not,
}

impl UnaryOp {
    pub fn from_token_kind(kind: &TokenKind) -> Option<Self> {
        match kind {
            TokenKind::Plus => Some(Self::Positive),
            TokenKind::Minus => Some(Self::Negative),
            TokenKind::Not => Some(Self::Not),
            _ => None,
        }
    }

    pub fn lexeme(self) -> &'static str {
        match self {
            Self::Positive => "+",
            Self::Negative => "-",
            Self::Not => "!",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Comma,
    Assign,
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    Equal,
    NotEqual,
    LogicalAnd,
    LogicalOr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Associativity {
    Left,
    Right,
}

impl BinaryOp {
    pub fn from_token_kind(kind: &TokenKind) -> Option<Self> {
        match kind {
            TokenKind::Comma => Some(Self::Comma),
            TokenKind::Assign => Some(Self::Assign),
            TokenKind::Star => Some(Self::Mul),
            TokenKind::Slash => Some(Self::Div),
            TokenKind::Percent => Some(Self::Rem),
            TokenKind::Plus => Some(Self::Add),
            TokenKind::Minus => Some(Self::Sub),
            TokenKind::Less => Some(Self::Less),
            TokenKind::LessEq => Some(Self::LessEq),
            TokenKind::Greater => Some(Self::Greater),
            TokenKind::GreaterEq => Some(Self::GreaterEq),
            TokenKind::Eq => Some(Self::Equal),
            TokenKind::NotEq => Some(Self::NotEqual),
            TokenKind::AndAnd => Some(Self::LogicalAnd),
            TokenKind::OrOr => Some(Self::LogicalOr),
            _ => None,
        }
    }

    pub fn lexeme(self) -> &'static str {
        match self {
            Self::Comma => ",",
            Self::Assign => "=",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Less => "<",
            Self::LessEq => "<=",
            Self::Greater => ">",
            Self::GreaterEq => ">=",
            Self::Equal => "==",
            Self::NotEqual => "!=",
            Self::LogicalAnd => "&&",
            Self::LogicalOr => "||",
        }
    }

    pub fn precedence(self) -> u8 {
        match self {
            Self::Comma => 1,
            Self::Assign => 2,
            Self::LogicalOr => 3,
            Self::LogicalAnd => 4,
            Self::Equal | Self::NotEqual => 5,
            Self::Less | Self::LessEq | Self::Greater | Self::GreaterEq => 6,
            Self::Add | Self::Sub => 7,
            Self::Mul | Self::Div | Self::Rem => 8,
        }
    }

    pub fn associativity(self) -> Associativity {
        match self {
            Self::Assign => Associativity::Right,
            Self::Comma
            | Self::Mul
            | Self::Div
            | Self::Rem
            | Self::Add
            | Self::Sub
            | Self::Less
            | Self::LessEq
            | Self::Greater
            | Self::GreaterEq
            | Self::Equal
            | Self::NotEqual
            | Self::LogicalAnd
            | Self::LogicalOr => Associativity::Left,
        }
    }
}

impl fmt::Display for BType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lexeme())
    }
}

impl fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lexeme())
    }
}

impl fmt::Display for BinaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lexeme())
    }
}

impl fmt::Display for CompUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut printer = AstPrinter::new(f);
        printer.comp_unit(self)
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
        match decl {
            Decl::Const(decl) => self.const_decl(decl, indent),
            Decl::Var(decl) => self.var_decl(decl, indent),
        }
    }

    fn const_decl(&mut self, decl: &ConstDecl, indent: usize) -> fmt::Result {
        self.line(indent, format_args!("ConstDecl type={}", decl.btype))?;
        for def in &decl.defs {
            self.const_def(def, indent + 1)?;
        }
        Ok(())
    }

    fn const_def(&mut self, def: &ConstDef, indent: usize) -> fmt::Result {
        self.line(indent, "ConstDef")?;
        self.declarator(&def.declarator, indent + 1)?;
        self.line(indent + 1, "Init")?;
        self.expr(&def.init, indent + 2)
    }

    fn var_decl(&mut self, decl: &VarDecl, indent: usize) -> fmt::Result {
        self.line(indent, format_args!("VarDecl type={}", decl.btype))?;
        for def in &decl.defs {
            self.var_def(def, indent + 1)?;
        }
        Ok(())
    }

    fn var_def(&mut self, def: &VarDef, indent: usize) -> fmt::Result {
        self.line(indent, "VarDef")?;
        self.declarator(&def.declarator, indent + 1)?;
        if let Some(init) = &def.init {
            self.line(indent + 1, "Init")?;
            self.expr(init, indent + 2)?;
        }
        Ok(())
    }

    fn declarator(&mut self, declarator: &Declarator, indent: usize) -> fmt::Result {
        self.declarator_ops(declarator, 0, indent)
    }

    fn declarator_ops(
        &mut self,
        declarator: &Declarator,
        op_index: usize,
        indent: usize,
    ) -> fmt::Result {
        match declarator.ops.get(op_index) {
            Some(DeclaratorOp::Pointer { .. }) => {
                self.line(indent, "PointerDecl")?;
                self.line(indent + 1, "Base")?;
                self.declarator_ops(declarator, op_index + 1, indent + 2)
            }
            Some(DeclaratorOp::Array { length, .. }) => {
                self.line(indent, "ArrayDecl")?;
                self.line(indent + 1, "Base")?;
                self.declarator_ops(declarator, op_index + 1, indent + 2)?;
                if let Some(length) = length {
                    self.line(indent + 1, "Length")?;
                    self.expr(length, indent + 2)?;
                }
                Ok(())
            }
            None => self.line(
                indent,
                format_args!("IdentifierDecl name={}", declarator.ident.name),
            ),
        }
    }

    fn func_def(&mut self, func: &FuncDef, indent: usize) -> fmt::Result {
        self.line(
            indent,
            format_args!("FuncDef name={} return={}", func.name, func.return_type),
        )?;
        self.line(indent + 1, "Params")?;
        for param in &func.params {
            self.func_param(param, indent + 2)?;
        }
        self.line(indent + 1, "Body")?;
        self.block(&func.body, indent + 2)
    }

    fn func_param(&mut self, param: &FuncParam, indent: usize) -> fmt::Result {
        self.line(indent, format_args!("FuncParam type={}", param.btype))?;
        self.declarator(&param.declarator, indent + 1)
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
            StmtKind::Expr(Some(expr)) => {
                self.line(indent, "ExprStmt")?;
                self.expr(expr, indent + 1)
            }
            StmtKind::Expr(None) => self.line(indent, "ExprStmt empty"),
            StmtKind::Block(block) => {
                self.line(indent, "BlockStmt")?;
                self.block(block, indent + 1)
            }
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.line(indent, "If")?;
                self.line(indent + 1, "Condition")?;
                self.expr(condition, indent + 2)?;
                self.line(indent + 1, "Then")?;
                self.stmt(then_branch, indent + 2)?;
                if let Some(else_branch) = else_branch {
                    self.line(indent + 1, "Else")?;
                    self.stmt(else_branch, indent + 2)?;
                }
                Ok(())
            }
            StmtKind::While { condition, body } => {
                self.line(indent, "While")?;
                self.line(indent + 1, "Condition")?;
                self.expr(condition, indent + 2)?;
                self.line(indent + 1, "Body")?;
                self.stmt(body, indent + 2)
            }
            StmtKind::Break => self.line(indent, "Break"),
            StmtKind::Continue => self.line(indent, "Continue"),
            StmtKind::Return(Some(expr)) => {
                self.line(indent, "Return")?;
                self.expr(expr, indent + 1)
            }
            StmtKind::Return(None) => self.line(indent, "Return void"),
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
            ExprKind::Unary { op, operand } => {
                self.line(indent, format_args!("UnaryExpr op=`{op}`"))?;
                self.expr(operand, indent + 1)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.line(indent, format_args!("BinaryExpr op=`{op}`"))?;
                self.expr(lhs, indent + 1)?;
                self.expr(rhs, indent + 1)
            }
            ExprKind::Call { callee, args } => {
                self.line(indent, "CallExpr")?;
                self.line(indent + 1, "Callee")?;
                self.expr(callee, indent + 2)?;
                self.line(indent + 1, "Args")?;
                for arg in args {
                    self.expr(arg, indent + 2)?;
                }
                Ok(())
            }
            ExprKind::Index { base, index } => {
                self.line(indent, "IndexExpr")?;
                self.line(indent + 1, "Base")?;
                self.expr(base, indent + 2)?;
                self.line(indent + 1, "Index")?;
                self.expr(index, indent + 2)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Associativity, BType, BTypeKind, BinaryOp, Block, BlockItem, CompUnit, CompUnitItem, Expr,
        ExprKind, FuncDef, Stmt, StmtKind, UnaryOp,
    };
    use crate::frontend::token::{Span, TokenKind};

    #[test]
    fn display_frontend_types() {
        assert_eq!(
            BType {
                kind: BTypeKind::Int,
                span: Span::default(),
            }
            .to_string(),
            "int"
        );
        assert_eq!(
            BType {
                kind: BTypeKind::Bool,
                span: Span::default(),
            }
            .to_string(),
            "bool"
        );
        assert_eq!(
            BType {
                kind: BTypeKind::Void,
                span: Span::default(),
            }
            .to_string(),
            "void"
        );
    }

    #[test]
    fn map_unary_operators_from_tokens() {
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Plus),
            Some(UnaryOp::Positive)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Minus),
            Some(UnaryOp::Negative)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Not),
            Some(UnaryOp::Not)
        );
        assert_eq!(UnaryOp::from_token_kind(&TokenKind::Star), None);
    }

    #[test]
    fn map_binary_operators_from_tokens() {
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Assign),
            Some(BinaryOp::Assign)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Comma),
            Some(BinaryOp::Comma)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Plus),
            Some(BinaryOp::Add)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Eq),
            Some(BinaryOp::Equal)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::AndAnd),
            Some(BinaryOp::LogicalAnd)
        );
        assert_eq!(BinaryOp::from_token_kind(&TokenKind::LParen), None);
    }

    #[test]
    fn order_binary_operator_precedence() {
        assert!(BinaryOp::Mul.precedence() > BinaryOp::Add.precedence());
        assert!(BinaryOp::Add.precedence() > BinaryOp::Less.precedence());
        assert!(BinaryOp::Less.precedence() > BinaryOp::Equal.precedence());
        assert!(BinaryOp::Equal.precedence() > BinaryOp::LogicalAnd.precedence());
        assert!(BinaryOp::LogicalAnd.precedence() > BinaryOp::LogicalOr.precedence());
        assert!(BinaryOp::LogicalOr.precedence() > BinaryOp::Assign.precedence());
        assert!(BinaryOp::Assign.precedence() > BinaryOp::Comma.precedence());
    }

    #[test]
    fn record_binary_operator_associativity() {
        assert_eq!(BinaryOp::Assign.associativity(), Associativity::Right);
        assert_eq!(BinaryOp::Comma.associativity(), Associativity::Left);
        assert_eq!(BinaryOp::Add.associativity(), Associativity::Left);
    }

    #[test]
    fn build_expression_tree_with_spans() {
        let span = Span::default();
        let expr = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr {
                    kind: ExprKind::Identifier("lhs".into()),
                    span,
                }),
                rhs: Box::new(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Negative,
                        operand: Box::new(Expr {
                            kind: ExprKind::IntLiteral("1".into()),
                            span,
                        }),
                    },
                    span,
                }),
            },
            span,
        };

        assert_eq!(expr.span, span);
        assert!(matches!(expr.kind, ExprKind::Binary { .. }));
    }

    #[test]
    fn build_statement_tree_with_spans() {
        let span = Span::default();
        let stmt = Stmt {
            kind: StmtKind::Return(Some(Expr {
                kind: ExprKind::IntLiteral("0".into()),
                span,
            })),
            span,
        };

        assert_eq!(stmt.span, span);
        assert!(matches!(stmt.kind, StmtKind::Return(Some(_))));
    }

    #[test]
    fn pretty_print_ast_as_indented_tree() {
        let span = Span::default();
        let unit = CompUnit {
            items: vec![CompUnitItem::FuncDef(FuncDef {
                return_type: BType {
                    kind: BTypeKind::Int,
                    span,
                },
                name: "main".into(),
                params: Vec::new(),
                body: Block {
                    items: vec![BlockItem::Stmt(Stmt {
                        kind: StmtKind::Return(Some(Expr {
                            kind: ExprKind::IntLiteral("0".into()),
                            span,
                        })),
                        span,
                    })],
                    span,
                },
                span,
            })],
            span,
        };

        assert_eq!(
            unit.to_string(),
            "CompUnit\n  FuncDef name=main return=int\n    Params\n    Body\n      Block\n        Return\n          IntLiteral value=0\n"
        );
    }
}
