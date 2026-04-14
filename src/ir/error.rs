use std::fmt;

use crate::frontend::token::Span;
use crate::sema::SemanticError;

#[derive(Debug)]
pub enum IrError {
    Semantic(SemanticError),
    Io(std::io::Error),
    Lowering { message: String, span: Option<Span> },
}

impl IrError {
    pub fn lowering(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::Lowering {
            message: message.into(),
            span,
        }
    }
}

impl fmt::Display for IrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Semantic(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Lowering { message, span } => match span {
                Some(span) => write!(f, "{message} at {:?}", span),
                None => f.write_str(message),
            },
        }
    }
}

impl std::error::Error for IrError {}

impl From<SemanticError> for IrError {
    fn from(value: SemanticError) -> Self {
        Self::Semantic(value)
    }
}

impl From<std::io::Error> for IrError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}
