use std::fmt;

use crate::frontend::ast::{BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::Type;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticError {
    pub kind: SemanticErrorKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticErrorKind {
    DuplicateSymbol {
        name: String,
        previous_span: Span,
    },
    UndefinedSymbol {
        name: String,
    },
    InvalidAssignmentTarget,
    AssignToImmutable {
        name: String,
    },
    InvalidUnaryOperand {
        op: UnaryOp,
        found: Type,
    },
    InvalidBinaryOperands {
        op: BinaryOp,
        lhs: Type,
        rhs: Type,
    },
    TypeMismatch {
        expected: Type,
        found: Type,
        context: &'static str,
    },
    UnsizedArrayOutsideParam,
    InvalidArrayLengthOmission,
    InvalidArrayLength,
    ExcessInitializerElements,
    InvalidScalarInitializer,
    FunctionInitializer,
    InvalidIntegerLiteral,
    NonConstantExpression {
        context: &'static str,
    },
    NotCallable {
        found: Type,
    },
    ArgumentCountMismatch {
        expected: usize,
        found: usize,
    },
    InvalidIndexBase {
        found: Type,
    },
    BreakOutsideLoop,
    ContinueOutsideLoop,
    MissingReturnValue {
        expected: Type,
    },
    UnexpectedReturnValue,
}

impl fmt::Display for SemanticErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateSymbol {
                name,
                previous_span,
            } => write!(
                f,
                "duplicate declaration of `{name}` (previous declaration @ {previous_span})"
            ),
            Self::UndefinedSymbol { name } => write!(f, "undefined symbol `{name}`"),
            Self::InvalidAssignmentTarget => f.write_str("assignment target is not assignable"),
            Self::AssignToImmutable { name } => {
                write!(f, "cannot assign to immutable symbol `{name}`")
            }
            Self::InvalidUnaryOperand { op, found } => {
                write!(f, "operator `{op}` cannot be applied to `{found}`")
            }
            Self::InvalidBinaryOperands { op, lhs, rhs } => write!(
                f,
                "operator `{op}` cannot be applied to `{lhs}` and `{rhs}`"
            ),
            Self::TypeMismatch {
                expected,
                found,
                context,
            } => write!(f, "{context} expects `{expected}`, found `{found}`"),
            Self::UnsizedArrayOutsideParam => {
                f.write_str("only function parameters may omit an array length")
            }
            Self::InvalidArrayLengthOmission => {
                f.write_str("only the outermost array declarator may omit its length")
            }
            Self::InvalidArrayLength => f.write_str("array length must be non-negative"),
            Self::ExcessInitializerElements => f.write_str("excess initializer elements"),
            Self::InvalidScalarInitializer => {
                f.write_str("scalar initializer must be an expression")
            }
            Self::FunctionInitializer => f.write_str("functions cannot have initializer values"),
            Self::InvalidIntegerLiteral => f.write_str("integer literal is out of range"),
            Self::NonConstantExpression { context } => {
                write!(f, "{context} must be a constant expression")
            }
            Self::NotCallable { found } => write!(f, "value of type `{found}` is not callable"),
            Self::ArgumentCountMismatch { expected, found } => {
                write!(f, "function expects {expected} arguments, found {found}")
            }
            Self::InvalidIndexBase { found } => write!(f, "type `{found}` cannot be indexed"),
            Self::BreakOutsideLoop => f.write_str("`break` is only valid inside a loop"),
            Self::ContinueOutsideLoop => f.write_str("`continue` is only valid inside a loop"),
            Self::MissingReturnValue { expected } => {
                write!(f, "return statement must produce a `{expected}` value")
            }
            Self::UnexpectedReturnValue => f.write_str("void function cannot return a value"),
        }
    }
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.kind, self.span)
    }
}

impl std::error::Error for SemanticError {}
