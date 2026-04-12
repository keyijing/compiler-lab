use std::fmt;

use crate::frontend::token::{Span, TokenKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKind {
    Int,
    Bool,
    Void,
}

impl TypeKind {
    pub fn lexeme(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Void => "void",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Type {
    pub kind: TypeKind,
    pub span: Span,
}

impl Type {
    pub fn lexeme(self) -> &'static str {
        self.kind.lexeme()
    }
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
    pub fn span(&self) -> Span {
        match self {
            Self::Decl(decl) => decl.span(),
            Self::FuncDef(func) => func.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Decl {
    Const(ConstDecl),
    Var(VarDecl),
}

impl Decl {
    pub fn span(&self) -> Span {
        match self {
            Self::Const(decl) => decl.span,
            Self::Var(decl) => decl.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstDecl {
    pub btype: Type,
    pub defs: Vec<ConstDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstDef {
    pub name: String,
    pub init: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarDecl {
    pub btype: Type,
    pub defs: Vec<VarDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VarDef {
    pub name: String,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncDef {
    pub return_type: Type,
    pub name: String,
    pub params: Vec<FuncParam>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncParam {
    pub btype: Type,
    pub name: String,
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

impl fmt::Display for Type {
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

#[cfg(test)]
mod tests {
    use super::{Associativity, BinaryOp, Expr, ExprKind, Stmt, StmtKind, Type, TypeKind, UnaryOp};
    use crate::frontend::token::{Span, TokenKind};

    #[test]
    fn display_frontend_types() {
        assert_eq!(
            Type {
                kind: TypeKind::Int,
                span: Span::default(),
            }
            .to_string(),
            "int"
        );
        assert_eq!(
            Type {
                kind: TypeKind::Bool,
                span: Span::default(),
            }
            .to_string(),
            "bool"
        );
        assert_eq!(
            Type {
                kind: TypeKind::Void,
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
}
