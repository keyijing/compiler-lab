use std::fmt;
use std::iter::Peekable;
use std::str::CharIndices;

use crate::frontend::token::{SourcePos, Span, Token, TokenKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub kind: LexErrorKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexErrorKind {
    UnexpectedCharacter(char),
    InvalidNumberLiteral,
    UnterminatedBlockComment,
}

impl fmt::Display for LexErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCharacter(ch) => write!(f, "unexpected character `{ch}`"),
            Self::InvalidNumberLiteral => f.write_str("invalid number literal"),
            Self::UnterminatedBlockComment => f.write_str("unterminated block comment"),
        }
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.kind, self.span)
    }
}

impl std::error::Error for LexError {}

pub struct Lexer<'src> {
    source: &'src str,
    chars: Peekable<CharIndices<'src>>,
    position: SourcePos,
    finished: bool,
}

impl<'src> Lexer<'src> {
    pub fn new(source: &'src str) -> Self {
        Self {
            source,
            chars: source.char_indices().peekable(),
            position: SourcePos {
                byte: 0,
                line: 1,
                column: 1,
            },
            finished: false,
        }
    }

    pub fn tokenize(source: &'src str) -> Result<Vec<Token>, LexError> {
        Self::new(source).collect()
    }

    fn next_token(&mut self) -> Result<Option<Token>, LexError> {
        self.skip_trivia()?;

        let Some((start_byte, ch)) = self.peek() else {
            return Ok(None);
        };
        let start = self.position;

        if is_identifier_start(ch) {
            return Ok(Some(self.lex_identifier(start_byte, start)));
        }

        if ch.is_ascii_digit() {
            return self.lex_number(start_byte, start).map(Some);
        }

        let kind = match ch {
            '+' => {
                self.bump();
                TokenKind::Plus
            }
            '-' => {
                self.bump();
                TokenKind::Minus
            }
            '*' => {
                self.bump();
                TokenKind::Star
            }
            '%' => {
                self.bump();
                TokenKind::Percent
            }
            ',' => {
                self.bump();
                TokenKind::Comma
            }
            ';' => {
                self.bump();
                TokenKind::Semicolon
            }
            '(' => {
                self.bump();
                TokenKind::LParen
            }
            ')' => {
                self.bump();
                TokenKind::RParen
            }
            '[' => {
                self.bump();
                TokenKind::LBracket
            }
            ']' => {
                self.bump();
                TokenKind::RBracket
            }
            '{' => {
                self.bump();
                TokenKind::LBrace
            }
            '}' => {
                self.bump();
                TokenKind::RBrace
            }
            '/' => {
                self.bump();
                TokenKind::Slash
            }
            '=' => {
                self.bump();
                if self.consume_if('=') {
                    TokenKind::Eq
                } else {
                    TokenKind::Assign
                }
            }
            '!' => {
                self.bump();
                if self.consume_if('=') {
                    TokenKind::NotEq
                } else {
                    TokenKind::Not
                }
            }
            '<' => {
                self.bump();
                if self.consume_if('=') {
                    TokenKind::LessEq
                } else {
                    TokenKind::Less
                }
            }
            '>' => {
                self.bump();
                if self.consume_if('=') {
                    TokenKind::GreaterEq
                } else {
                    TokenKind::Greater
                }
            }
            '&' => {
                self.bump();
                if self.consume_if('&') {
                    TokenKind::AndAnd
                } else {
                    return Err(LexError {
                        kind: LexErrorKind::UnexpectedCharacter('&'),
                        span: Span {
                            start,
                            end: self.position,
                        },
                    });
                }
            }
            '|' => {
                self.bump();
                if self.consume_if('|') {
                    TokenKind::OrOr
                } else {
                    return Err(LexError {
                        kind: LexErrorKind::UnexpectedCharacter('|'),
                        span: Span {
                            start,
                            end: self.position,
                        },
                    });
                }
            }
            _ => {
                self.bump();
                return Err(LexError {
                    kind: LexErrorKind::UnexpectedCharacter(ch),
                    span: Span {
                        start,
                        end: self.position,
                    },
                });
            }
        };

        Ok(Some(Token {
            kind,
            span: Span {
                start,
                end: self.position,
            },
        }))
    }

    fn lex_identifier(&mut self, start_byte: usize, start: SourcePos) -> Token {
        self.bump();
        while let Some((_, ch)) = self.peek() {
            if !is_identifier_continue(ch) {
                break;
            }
            self.bump();
        }

        let lexeme = self.source[start_byte..self.position.byte].to_string();
        Token {
            kind: TokenKind::from_identifier(lexeme),
            span: Span {
                start,
                end: self.position,
            },
        }
    }

    fn lex_number(&mut self, start_byte: usize, start: SourcePos) -> Result<Token, LexError> {
        self.bump();
        while let Some((_, ch)) = self.peek() {
            if !is_identifier_continue(ch) {
                break;
            }
            self.bump();
        }

        let literal = &self.source[start_byte..self.position.byte];

        if !is_valid_number_literal(literal) {
            return Err(LexError {
                kind: LexErrorKind::InvalidNumberLiteral,
                span: Span {
                    start,
                    end: self.position,
                },
            });
        }

        Ok(Token {
            kind: TokenKind::IntLiteral(literal.to_string()),
            span: Span {
                start,
                end: self.position,
            },
        })
    }

    fn skip_trivia(&mut self) -> Result<(), LexError> {
        loop {
            while let Some((_, ch)) = self.peek() {
                if !ch.is_whitespace() {
                    break;
                }
                self.bump();
            }

            if !self.starts_with("//") && !self.starts_with("/*") {
                return Ok(());
            }

            if self.starts_with("//") {
                self.bump();
                self.bump();
                while let Some((_, ch)) = self.peek() {
                    self.bump();
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }

            let start = self.position;
            self.bump();
            self.bump();
            let mut terminated = false;
            while self.peek().is_some() {
                if self.starts_with("*/") {
                    self.bump();
                    self.bump();
                    terminated = true;
                    break;
                }
                self.bump();
            }

            if !terminated {
                return Err(LexError {
                    kind: LexErrorKind::UnterminatedBlockComment,
                    span: Span {
                        start,
                        end: self.position,
                    },
                });
            }
        }
    }

    fn starts_with(&mut self, expected: &str) -> bool {
        let mut iter = self.chars.clone();
        for expected_ch in expected.chars() {
            match iter.next() {
                Some((_, ch)) if ch == expected_ch => {}
                _ => return false,
            }
        }
        true
    }

    fn consume_if(&mut self, expected: char) -> bool {
        match self.peek() {
            Some((_, ch)) if ch == expected => {
                self.bump();
                true
            }
            _ => false,
        }
    }

    fn peek(&mut self) -> Option<(usize, char)> {
        self.chars.peek().copied()
    }

    fn bump(&mut self) -> Option<(usize, char)> {
        let next = self.chars.next()?;
        let (_, ch) = next;
        self.position.byte += ch.len_utf8();
        if ch == '\n' {
            self.position.line += 1;
            self.position.column = 1;
        } else {
            self.position.column += 1;
        }
        Some(next)
    }
}

impl<'src> Iterator for Lexer<'src> {
    type Item = Result<Token, LexError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }

        match self.next_token() {
            Ok(Some(token)) => Some(Ok(token)),
            Ok(None) => {
                self.finished = true;
                None
            }
            Err(error) => {
                self.finished = true;
                Some(Err(error))
            }
        }
    }
}

fn is_identifier_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}

fn is_identifier_continue(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

fn is_valid_number_literal(literal: &str) -> bool {
    if literal == "0" {
        return true;
    }

    if let Some(digits) = literal
        .strip_prefix("0x")
        .or_else(|| literal.strip_prefix("0X"))
    {
        return !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_hexdigit());
    }

    if literal.starts_with('0') {
        return literal[1..].chars().all(|ch| matches!(ch, '0'..='7'));
    }

    literal.chars().all(|ch| ch.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::{LexError, LexErrorKind, Lexer};
    use crate::frontend::token::{Span, Token, TokenKind};

    #[test]
    fn lex_basic_program() {
        let tokens = Lexer::tokenize("const bool flag = true && false;").unwrap();
        let kinds = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            vec![
                TokenKind::KwConst,
                TokenKind::KwBool,
                TokenKind::Identifier("flag".into()),
                TokenKind::Assign,
                TokenKind::BoolLiteral(true),
                TokenKind::AndAnd,
                TokenKind::BoolLiteral(false),
                TokenKind::Semicolon,
            ]
        );
    }

    #[test]
    fn skip_whitespace_and_comments() {
        let tokens = Lexer::tokenize("// line\n/* block */return 0;").unwrap();
        let kinds = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            vec![
                TokenKind::KwReturn,
                TokenKind::IntLiteral("0".into()),
                TokenKind::Semicolon,
            ]
        );
    }

    #[test]
    fn track_token_span() {
        let token = Lexer::new("\n  abc").next().unwrap().unwrap();

        assert_eq!(
            token,
            Token {
                kind: TokenKind::Identifier("abc".into()),
                span: crate::frontend::token::Span {
                    start: crate::frontend::token::SourcePos {
                        byte: 3,
                        line: 2,
                        column: 3,
                    },
                    end: crate::frontend::token::SourcePos {
                        byte: 6,
                        line: 2,
                        column: 6,
                    },
                },
            }
        );
    }

    #[test]
    fn reject_invalid_number_literal() {
        let error = Lexer::tokenize("09").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::InvalidNumberLiteral);

        let error = Lexer::tokenize("123_abc").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::InvalidNumberLiteral);

        let error = Lexer::tokenize("0x1g").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::InvalidNumberLiteral);
    }

    #[test]
    fn reject_unterminated_block_comment() {
        let error = Lexer::tokenize("/* comment").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::UnterminatedBlockComment);
    }

    #[test]
    fn reject_lone_logical_operator_character() {
        let error = Lexer::tokenize("a & b").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::UnexpectedCharacter('&'));
    }

    #[test]
    fn display_lex_error() {
        let error = LexError {
            kind: LexErrorKind::UnexpectedCharacter('&'),
            span: Span::default(),
        };

        assert_eq!(error.to_string(), "unexpected character `&` @ 0:0..0:0");
    }
}
