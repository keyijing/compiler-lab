use std::fmt;

use crate::frontend::ast::{BType, BTypeKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayLength {
    Omitted,
    Const(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    BType {
        kind: BTypeKind,
        is_const: bool,
    },
    Pointer(Box<Type>),
    Array {
        element: Box<Type>,
        length: ArrayLength,
    },
    Function(FunctionType),
}

impl Type {
    pub fn from_btype(ty: BType) -> Self {
        Self::BType {
            kind: ty.kind,
            is_const: false,
        }
    }

    pub const fn int() -> Self {
        Self::BType {
            kind: BTypeKind::Int,
            is_const: false,
        }
    }

    pub const fn bool() -> Self {
        Self::BType {
            kind: BTypeKind::Bool,
            is_const: false,
        }
    }

    pub const fn void() -> Self {
        Self::BType {
            kind: BTypeKind::Void,
            is_const: false,
        }
    }

    pub fn with_const(self, is_const: bool) -> Self {
        match self {
            Self::BType { kind, .. } => Self::BType { kind, is_const },
            Self::Pointer(pointee) => Self::Pointer(pointee),
            Self::Array { element, length } => Self::Array { element, length },
            Self::Function(function) => Self::Function(function),
        }
    }

    pub fn is_scalar(&self) -> bool {
        matches!(
            self,
            Self::BType {
                kind: BTypeKind::Int | BTypeKind::Bool,
                ..
            }
        )
    }

    pub fn is_void(&self) -> bool {
        matches!(
            self,
            Self::BType {
                kind: BTypeKind::Void,
                ..
            }
        )
    }

    pub fn is_const(&self) -> bool {
        match self {
            Self::BType { is_const, .. } => *is_const,
            Self::Pointer(_) => false,
            Self::Array { .. } => true,
            Self::Function(_) => false,
        }
    }

    fn matches_ignoring_const(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::BType { kind: lhs, .. }, Self::BType { kind: rhs, .. }) => lhs == rhs,
            (Self::Pointer(lhs), Self::Pointer(rhs)) => lhs.matches_ignoring_const(rhs),
            (
                Self::Array {
                    element: lhs_element,
                    length: lhs_length,
                    ..
                },
                Self::Array {
                    element: rhs_element,
                    length: rhs_length,
                    ..
                },
            ) => lhs_length == rhs_length && lhs_element.matches_ignoring_const(rhs_element),
            (Self::Function(lhs), Self::Function(rhs)) => lhs.matches_ignoring_const(rhs),
            _ => false,
        }
    }

    pub fn can_implicitly_convert_to(&self, target: &Self) -> bool {
        self.matches_ignoring_const(target)
            || matches!(
                (self, target),
                (Self::Array { element, .. }, Self::Pointer(target))
                    if element.matches_ignoring_const(target)
            )
            || (self.is_scalar() && target.is_scalar())
    }

    pub fn size(&self) -> Option<usize> {
        match self {
            Self::BType { kind, .. } => Some(match kind {
                BTypeKind::Int | BTypeKind::Bool => 4,
                BTypeKind::Void => 0,
            }),
            Self::Pointer(_) | Self::Function(_) => Some(4),
            Self::Array { element, length } => {
                let ArrayLength::Const(length) = length else {
                    return None;
                };
                element.size()?.checked_mul(usize::try_from(*length).ok()?)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionType {
    pub return_type: Box<Type>,
    pub params: Vec<Type>,
}

impl FunctionType {
    fn matches_ignoring_const(&self, other: &Self) -> bool {
        self.params.len() == other.params.len()
            && self.return_type.matches_ignoring_const(&other.return_type)
            && self
                .params
                .iter()
                .zip(other.params.iter())
                .all(|(lhs, rhs)| lhs.matches_ignoring_const(rhs))
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BType { kind, is_const } => {
                if *is_const {
                    write!(f, "const {}", kind.lexeme())
                } else {
                    f.write_str(kind.lexeme())
                }
            }
            Self::Pointer(pointee) => write!(f, "*{pointee}"),
            Self::Array { element, length } => {
                f.write_str("[")?;
                match length {
                    ArrayLength::Omitted => {}
                    ArrayLength::Const(length) => write!(f, "{length}")?,
                }
                write!(f, "]{element}")
            }
            Self::Function(function) => function.fmt(f),
        }
    }
}

impl fmt::Display for FunctionType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fn(")?;
        for (index, param) in self.params.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{param}")?;
        }
        write!(f, ") -> {}", self.return_type)
    }
}
