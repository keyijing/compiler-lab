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

    pub const fn fixed_lexeme(&self) -> Option<&'static str> {
        match self {
            Self::KwConst => Some("const"),
            Self::KwInt => Some("int"),
            Self::KwBool => Some("bool"),
            Self::KwVoid => Some("void"),
            Self::KwIf => Some("if"),
            Self::KwElse => Some("else"),
            Self::KwWhile => Some("while"),
            Self::KwBreak => Some("break"),
            Self::KwContinue => Some("continue"),
            Self::KwReturn => Some("return"),
            Self::BoolLiteral(true) => Some("true"),
            Self::BoolLiteral(false) => Some("false"),
            Self::Plus => Some("+"),
            Self::Minus => Some("-"),
            Self::Star => Some("*"),
            Self::Slash => Some("/"),
            Self::Percent => Some("%"),
            Self::Assign => Some("="),
            Self::Eq => Some("=="),
            Self::NotEq => Some("!="),
            Self::Less => Some("<"),
            Self::LessEq => Some("<="),
            Self::Greater => Some(">"),
            Self::GreaterEq => Some(">="),
            Self::Not => Some("!"),
            Self::AndAnd => Some("&&"),
            Self::OrOr => Some("||"),
            Self::Comma => Some(","),
            Self::Semicolon => Some(";"),
            Self::LParen => Some("("),
            Self::RParen => Some(")"),
            Self::LBracket => Some("["),
            Self::RBracket => Some("]"),
            Self::LBrace => Some("{"),
            Self::RBrace => Some("}"),
            Self::Identifier(_) | Self::IntLiteral(_) => None,
        }
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::Identifier(_) => "identifier",
            Self::IntLiteral(_) => "integer literal",
            Self::BoolLiteral(_) => "boolean literal",
            Self::KwConst => "`const`",
            Self::KwInt => "`int`",
            Self::KwBool => "`bool`",
            Self::KwVoid => "`void`",
            Self::KwIf => "`if`",
            Self::KwElse => "`else`",
            Self::KwWhile => "`while`",
            Self::KwBreak => "`break`",
            Self::KwContinue => "`continue`",
            Self::KwReturn => "`return`",
            Self::Plus => "`+`",
            Self::Minus => "`-`",
            Self::Star => "`*`",
            Self::Slash => "`/`",
            Self::Percent => "`%`",
            Self::Assign => "`=`",
            Self::Eq => "`==`",
            Self::NotEq => "`!=`",
            Self::Less => "`<`",
            Self::LessEq => "`<=`",
            Self::Greater => "`>`",
            Self::GreaterEq => "`>=`",
            Self::Not => "`!`",
            Self::AndAnd => "`&&`",
            Self::OrOr => "`||`",
            Self::Comma => "`,`",
            Self::Semicolon => "`;`",
            Self::LParen => "`(`",
            Self::RParen => "`)`",
            Self::LBracket => "`[`",
            Self::RBracket => "`]`",
            Self::LBrace => "`{`",
            Self::RBrace => "`}`",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TokenKind;

    #[test]
    fn classify_keywords_and_literals() {
        assert_eq!(TokenKind::from_identifier("int"), TokenKind::KwInt);
        assert_eq!(TokenKind::from_identifier("bool"), TokenKind::KwBool);
        assert_eq!(TokenKind::from_identifier("true"), TokenKind::BoolLiteral(true));
        assert_eq!(TokenKind::from_identifier("false"), TokenKind::BoolLiteral(false));
    }

    #[test]
    fn keep_plain_identifiers_as_identifiers() {
        assert_eq!(
            TokenKind::from_identifier("answer"),
            TokenKind::Identifier("answer".into())
        );
    }

    #[test]
    fn expose_fixed_lexeme_for_punctuation() {
        assert_eq!(TokenKind::AndAnd.fixed_lexeme(), Some("&&"));
        assert_eq!(TokenKind::Identifier("x".into()).fixed_lexeme(), None);
    }
}
