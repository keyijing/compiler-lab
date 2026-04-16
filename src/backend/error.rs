use std::fmt;

#[derive(Debug)]
pub enum BackendError {
    Fmt(fmt::Error),
    Lowering(String),
}

impl BackendError {
    pub fn lowering(message: impl Into<String>) -> Self {
        Self::Lowering(message.into())
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fmt(error) => write!(f, "{error}"),
            Self::Lowering(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BackendError {}

impl From<fmt::Error> for BackendError {
    fn from(value: fmt::Error) -> Self {
        Self::Fmt(value)
    }
}
