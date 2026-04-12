use std::fmt;
use std::iter::Peekable;

use crate::frontend::ast::{Associativity, BinaryOp, Expr, ExprKind, UnaryOp};
use crate::frontend::token::{Span, Token, TokenKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub kind: ParseErrorKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseErrorKind {
    UnexpectedToken {
        expected: &'static str,
        found: TokenKind,
    },
    UnexpectedEnd {
        expected: &'static str,
    },
}

#[derive(Debug)]
pub struct ParserState<I>
where
    I: Iterator<Item = Token>,
{
    tokens: Peekable<I>,
    last_span: Option<Span>,
    stop_condition: StopCondition,
}

pub type StopCondition = fn(&TokenKind) -> bool;

pub fn never_stop(_kind: &TokenKind) -> bool {
    false
}

#[derive(Debug)]
pub struct ExpressionParser;

#[derive(Debug)]
struct BinaryExpressionParser {
    min_precedence: u8,
}

#[derive(Debug)]
struct UnaryExpressionParser;

#[derive(Debug)]
struct PostfixExpressionParser;

#[derive(Debug)]
struct CallExpressionParser {
    callee: Expr,
}

#[derive(Debug)]
struct IndexExpressionParser {
    base: Expr,
}

#[derive(Debug)]
struct PrimaryExpressionParser;

impl<I> ParserState<I>
where
    I: Iterator<Item = Token>,
{
    pub fn new(tokens: I) -> Self {
        Self {
            tokens: tokens.peekable(),
            last_span: None,
            stop_condition: never_stop,
        }
    }

    fn with_stop_condition<T>(
        &mut self,
        stop_condition: StopCondition,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = self.stop_condition;
        self.stop_condition = stop_condition;
        let result = f(self);
        self.stop_condition = previous;
        result
    }

    fn peek_token_raw(&mut self) -> Option<&Token> {
        self.tokens.peek()
    }

    fn is_at_stop_condition(&mut self) -> bool {
        let stop_condition = self.stop_condition;
        match self.peek_token_raw() {
            Some(token) => stop_condition(&token.kind),
            None => false,
        }
    }

    pub fn peek_token(&mut self) -> Option<&Token> {
        if self.is_at_stop_condition() {
            None
        } else {
            self.peek_token_raw()
        }
    }

    pub fn peek_kind(&mut self) -> Option<TokenKind> {
        self.peek_token().map(|token| token.kind.clone())
    }

    fn next_token(&mut self) -> Option<Token> {
        let token = self.tokens.next();
        if let Some(token) = &token {
            self.last_span = Some(token.span);
        }
        token
    }

    fn peek_matches(&mut self, predicate: impl FnOnce(&TokenKind) -> bool) -> bool {
        self.peek_token()
            .map(|token| predicate(&token.kind))
            .unwrap_or(false)
    }

    fn expect_token(
        &mut self,
        expected: &'static str,
        predicate: impl FnOnce(&TokenKind) -> bool,
    ) -> Result<Token, ParseError> {
        match self.next_token() {
            Some(token) if predicate(&token.kind) => Ok(token),
            Some(token) => Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected,
                    found: token.kind,
                },
                span: token.span,
            }),
            None => Err(self.unexpected_end(expected)),
        }
    }

    fn unexpected_end(&self, expected: &'static str) -> ParseError {
        ParseError {
            kind: ParseErrorKind::UnexpectedEnd { expected },
            span: self.last_span.unwrap_or_default(),
        }
    }
}

impl ExpressionParser {
    pub fn parse<I>(state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        BinaryExpressionParser::new(1).parse(state)
    }
}

impl BinaryExpressionParser {
    pub fn new(min_precedence: u8) -> BinaryExpressionParser {
        Self {min_precedence}
    }

    fn parse<I>(&self, state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        let mut lhs = UnaryExpressionParser::parse(state)?;

        loop {
            let Some(token) = state.peek_token() else {
                break;
            };
            let Some(op) = BinaryOp::from_token_kind(&token.kind) else {
                break;
            };
            if op.precedence() < self.min_precedence {
                break;
            }

            state.next_token();
            let next_min_precedence = match op.associativity() {
                Associativity::Left => op.precedence() + 1,
                Associativity::Right => op.precedence(),
            };
            let rhs = Self::new(next_min_precedence).parse(state)?;
            let span = Span {
                start: lhs.span.start,
                end: rhs.span.end,
            };
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }

        Ok(lhs)
    }
}

impl UnaryExpressionParser {
    fn parse<I>(state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        if let Some(token) = state.peek_token() {
            if let Some(op) = UnaryOp::from_token_kind(&token.kind) {
                let token = state.next_token().expect("peeked token must exist");
                let operand = UnaryExpressionParser::parse(state)?;
                let span = Span {
                    start: token.span.start,
                    end: operand.span.end,
                };

                return Ok(Expr {
                    kind: ExprKind::Unary {
                        op,
                        operand: Box::new(operand),
                    },
                    span,
                });
            }
        }

        PostfixExpressionParser::parse(state)
    }
}

impl PostfixExpressionParser {
    fn parse<I>(state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        let mut expr = PrimaryExpressionParser::parse(state)?;

        loop {
            if state.peek_matches(|kind| matches!(kind, TokenKind::LParen)) {
                expr = CallExpressionParser::new(expr).parse(state)?;
                continue;
            }

            if state.peek_matches(|kind| matches!(kind, TokenKind::LBracket)) {
                expr = IndexExpressionParser::new(expr).parse(state)?;
                continue;
            }

            break;
        }

        Ok(expr)
    }
}

impl CallExpressionParser {
    pub fn new(callee: Expr) -> CallExpressionParser {
        Self { callee }
    }

    fn parse<I>(self, state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        state.expect_token("(", |kind| matches!(kind, TokenKind::LParen))?;
        let mut args = Vec::new();

        let closing = if state.peek_matches(|kind| matches!(kind, TokenKind::RParen)) {
            state.next_token().expect("peeked token must exist")
        } else {
            loop {
                args.push(
                    state.with_stop_condition(|kind| matches!(kind, TokenKind::Comma), ExpressionParser::parse)?,
                );

                let token = state.expect_token("',' or ')'", |kind| matches!(kind, TokenKind::Comma | TokenKind::RParen))?;
                if matches!(token.kind, TokenKind::RParen) {
                    break token;
                }
            }
        };

        let span = Span {
            start: self.callee.span.start,
            end: closing.span.end,
        };

        Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(self.callee),
                args,
            },
            span,
        })
    }
}

impl IndexExpressionParser {
    pub fn new(base: Expr) -> IndexExpressionParser {
        Self { base }
    }

    fn parse<I>(self, state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        state.expect_token("'['", |kind| matches!(kind, TokenKind::LBracket))?;
        let index = state.with_stop_condition(never_stop, ExpressionParser::parse)?;
        let closing = state.expect_token("']'", |kind| matches!(kind, TokenKind::RBracket))?;
        let span = Span {
            start: self.base.span.start,
            end: closing.span.end,
        };

        Ok(Expr {
            kind: ExprKind::Index {
                base: Box::new(self.base),
                index: Box::new(index),
            },
            span,
        })
    }
}

impl PrimaryExpressionParser {
    fn parse<I>(state: &mut ParserState<I>) -> Result<Expr, ParseError>
    where
        I: Iterator<Item = Token>,
    {
        let Some(token) = state.next_token() else {
            return Err(state.unexpected_end("expression"));
        };

        match token.kind {
            TokenKind::Identifier(name) => Ok(Expr {
                kind: ExprKind::Identifier(name),
                span: token.span,
            }),
            TokenKind::IntLiteral(literal) => Ok(Expr {
                kind: ExprKind::IntLiteral(literal),
                span: token.span,
            }),
            TokenKind::BoolLiteral(value) => Ok(Expr {
                kind: ExprKind::BoolLiteral(value),
                span: token.span,
            }),
            TokenKind::LParen => {
                let mut expr = state.with_stop_condition(never_stop, ExpressionParser::parse)?;
                let closing = state.expect_token("')'", |kind| matches!(kind, TokenKind::RParen))?;
                expr.span = Span {
                    start: token.span.start,
                    end: closing.span.end,
                };
                Ok(expr)
            }
            found => Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: "expression",
                    found,
                },
                span: token.span,
            }),
        }
    }
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedToken { expected, found } => {
                write!(f, "expected {}, found {}", expected, found)
            }
            Self::UnexpectedEnd { expected } => {
                write!(f, "expected {}, found end of input", expected)
            }
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} @ {}", self.kind, self.span)
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::{ExpressionParser, ParseError, ParseErrorKind, ParserState};
    use crate::frontend::ast::{BinaryOp, Expr, ExprKind, UnaryOp};
    use crate::frontend::lexer::Lexer;
    use crate::frontend::token::{Token, TokenKind};

    fn parse_complete_expression(tokens: Vec<Token>) -> Result<Expr, ParseError> {
        let mut state = ParserState::new(tokens.into_iter());
        let expr = ExpressionParser::parse(&mut state)?;

        if let Some(token) = state.peek_token() {
            return Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: "end of expression",
                    found: token.kind.clone(),
                },
                span: token.span,
            });
        }

        Ok(expr)
    }

    #[test]
    fn respect_binary_operator_precedence() {
        let tokens = Lexer::tokenize("1 + 2 * 3").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Binary {
                op: BinaryOp::Add,
                lhs,
                rhs,
            } => {
                assert!(matches!(lhs.kind, ExprKind::IntLiteral(ref value) if value == "1"));
                assert!(matches!(
                    rhs.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Mul,
                        ..
                    }
                ));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn parse_unary_call_and_index_chains() {
        let tokens = Lexer::tokenize("-foo(1, 2)[3]").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Negative,
                operand,
            } => match operand.kind {
                ExprKind::Index { base, index } => {
                    assert!(matches!(index.kind, ExprKind::IntLiteral(ref value) if value == "3"));
                    match base.kind {
                        ExprKind::Call { callee, args } => {
                            assert!(
                                matches!(callee.kind, ExprKind::Identifier(ref name) if name == "foo")
                            );
                            assert_eq!(args.len(), 2);
                        }
                        other => panic!("unexpected call base: {other:?}"),
                    }
                }
                other => panic!("unexpected unary operand: {other:?}"),
            },
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn preserve_grouped_expression_span() {
        let tokens = Lexer::tokenize("(1 + 2) * 3").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Binary {
                op: BinaryOp::Mul,
                lhs,
                rhs,
            } => {
                assert_eq!(lhs.span.start.column, 1);
                assert_eq!(lhs.span.end.column, 8);
                assert!(matches!(rhs.kind, ExprKind::IntLiteral(ref value) if value == "3"));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn reject_trailing_tokens_in_complete_parse() {
        let tokens = Lexer::tokenize("flag true").unwrap();
        let error = parse_complete_expression(tokens).unwrap_err();

        assert_eq!(
            error.kind,
            ParseErrorKind::UnexpectedToken {
                expected: "end of expression",
                found: TokenKind::BoolLiteral(true),
            }
        );
    }

    #[test]
    fn report_missing_closing_delimiter() {
        let tokens = Lexer::tokenize("foo(1, 2").unwrap();
        let error = parse_complete_expression(tokens).unwrap_err();

        assert_eq!(
            error.kind,
            ParseErrorKind::UnexpectedEnd {
                expected: "',' or ')'"
            }
        );
    }

    #[test]
    fn parser_can_stop_after_one_expression() {
        let tokens = Lexer::tokenize("foo(1) + bar[0] || baz").unwrap();
        let mut state = ParserState::new(tokens.into_iter());
        let expr = ExpressionParser::parse(&mut state).unwrap();

        assert!(matches!(
            expr.kind,
            ExprKind::Binary {
                op: BinaryOp::LogicalOr,
                ..
            }
        ));
    }

    #[test]
    fn parse_assignment_as_right_associative() {
        let tokens = Lexer::tokenize("a = b = c").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Binary {
                op: BinaryOp::Assign,
                lhs,
                rhs,
            } => {
                assert!(matches!(lhs.kind, ExprKind::Identifier(ref name) if name == "a"));
                assert!(matches!(
                    rhs.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    }
                ));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn parse_comma_as_binary_operator() {
        let tokens = Lexer::tokenize("a = 1, b = 2").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Binary {
                op: BinaryOp::Comma,
                lhs,
                rhs,
            } => {
                assert!(matches!(
                    lhs.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    }
                ));
                assert!(matches!(
                    rhs.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    }
                ));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn keep_call_argument_commas_outside_argument_expression() {
        let tokens = Lexer::tokenize("foo(a = 1, b = 2)").unwrap();
        let expr = parse_complete_expression(tokens).unwrap();

        match expr.kind {
            ExprKind::Call { callee, args } => {
                assert!(matches!(callee.kind, ExprKind::Identifier(ref name) if name == "foo"));
                assert_eq!(args.len(), 2);
                assert!(matches!(
                    args[0].kind,
                    ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    }
                ));
                assert!(matches!(
                    args[1].kind,
                    ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    }
                ));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }
}
