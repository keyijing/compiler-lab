use std::fmt;

use crate::frontend::token::{Span, TokenKind};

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
    use super::{Associativity, BinaryOp, Expr, ExprKind, UnaryOp};
    use crate::frontend::token::{Span, TokenKind};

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
}
