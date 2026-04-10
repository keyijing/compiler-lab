use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SourcePos {
    pub byte: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: SourcePos,
    pub end: SourcePos,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Identifier(String),
    IntLiteral(String),
    BoolLiteral(bool),

    KwConst,
    KwInt,
    KwBool,
    KwVoid,
    KwIf,
    KwElse,
    KwWhile,
    KwBreak,
    KwContinue,
    KwReturn,

    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    Not,
    AndAnd,
    OrOr,

    Comma,
    Semicolon,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
}

impl TokenKind {
    pub fn from_identifier(identifier: impl Into<String>) -> Self {
        let identifier = identifier.into();
        match identifier.as_str() {
            "const" => Self::KwConst,
            "int" => Self::KwInt,
            "bool" => Self::KwBool,
            "void" => Self::KwVoid,
            "if" => Self::KwIf,
            "else" => Self::KwElse,
            "while" => Self::KwWhile,
            "break" => Self::KwBreak,
            "continue" => Self::KwContinue,
            "return" => Self::KwReturn,
            "true" => Self::BoolLiteral(true),
            "false" => Self::BoolLiteral(false),
            _ => Self::Identifier(identifier),
        }
    }

    pub fn lexeme(&self) -> &str {
        match self {
            Self::Identifier(identifier) | Self::IntLiteral(identifier) => identifier,
            Self::BoolLiteral(true) => "true",
            Self::BoolLiteral(false) => "false",
            Self::KwConst => "const",
            Self::KwInt => "int",
            Self::KwBool => "bool",
            Self::KwVoid => "void",
            Self::KwIf => "if",
            Self::KwElse => "else",
            Self::KwWhile => "while",
            Self::KwBreak => "break",
            Self::KwContinue => "continue",
            Self::KwReturn => "return",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Star => "*",
            Self::Slash => "/",
            Self::Percent => "%",
            Self::Assign => "=",
            Self::Eq => "==",
            Self::NotEq => "!=",
            Self::Less => "<",
            Self::LessEq => "<=",
            Self::Greater => ">",
            Self::GreaterEq => ">=",
            Self::Not => "!",
            Self::AndAnd => "&&",
            Self::OrOr => "||",
            Self::Comma => ",",
            Self::Semicolon => ";",
            Self::LParen => "(",
            Self::RParen => ")",
            Self::LBracket => "[",
            Self::RBracket => "]",
            Self::LBrace => "{",
            Self::RBrace => "}",
        }
    }
}

impl fmt::Display for SourcePos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lexeme())
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.kind, self.span)
    }
}

#[cfg(test)]
mod tests {
    use super::{SourcePos, Span, Token, TokenKind};

    #[test]
    fn classify_keywords_and_literals() {
        assert_eq!(TokenKind::from_identifier("int"), TokenKind::KwInt);
        assert_eq!(TokenKind::from_identifier("bool"), TokenKind::KwBool);
        assert_eq!(
            TokenKind::from_identifier("true"),
            TokenKind::BoolLiteral(true)
        );
        assert_eq!(
            TokenKind::from_identifier("false"),
            TokenKind::BoolLiteral(false)
        );
    }

    #[test]
    fn keep_plain_identifiers_as_identifiers() {
        assert_eq!(
            TokenKind::from_identifier("answer"),
            TokenKind::Identifier("answer".into())
        );
    }

    #[test]
    fn expose_source_lexeme_for_all_tokens() {
        assert_eq!(TokenKind::Identifier("answer".into()).lexeme(), "answer");
        assert_eq!(TokenKind::IntLiteral("42".into()).lexeme(), "42");
        assert_eq!(TokenKind::BoolLiteral(true).lexeme(), "true");
        assert_eq!(TokenKind::KwWhile.lexeme(), "while");
        assert_eq!(TokenKind::Semicolon.lexeme(), ";");
    }

    #[test]
    fn display_tokens_format() {
        let token = Token {
            kind: TokenKind::Identifier("flag".into()),
            span: Span {
                start: SourcePos {
                    byte: 0,
                    line: 1,
                    column: 1,
                },
                end: SourcePos {
                    byte: 4,
                    line: 1,
                    column: 5,
                },
            },
        };

        assert_eq!(token.to_string(), "flag @ 1:1..1:5");
    }
}
