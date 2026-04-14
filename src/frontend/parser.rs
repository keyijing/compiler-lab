use std::fmt;

use crate::frontend::ast::{
    Associativity, BType, BTypeKind, BinaryOp, Block, BlockItem, CompUnit, CompUnitItem, ConstDecl,
    ConstDef, Decl, Declarator, DeclaratorOp, Expr, ExprKind, FuncDef, FuncParam, Ident, Stmt,
    StmtKind, UnaryOp,
    VarDecl, VarDef,
};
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

pub fn parse_comp_unit(tokens: Vec<Token>) -> Result<CompUnit, ParseError> {
    let mut state = ParserState::new(tokens);
    let unit = CompUnitParser.parse(&mut state)?;

    if let Some(token) = state.peek_token() {
        return Err(ParseError {
            kind: ParseErrorKind::UnexpectedToken {
                expected: "end of input",
                found: token.kind.clone(),
            },
            span: token.span,
        });
    }

    Ok(unit)
}

#[derive(Debug)]
struct ParserState {
    tokens: Vec<Token>,
    cursor: usize,
    last_span: Option<Span>,
}

impl ParserState {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            cursor: 0,
            last_span: None,
        }
    }

    fn checkpoint(&self) -> usize {
        self.cursor
    }

    fn rewind(&mut self, checkpoint: usize) {
        self.cursor = checkpoint;
        self.last_span = checkpoint
            .checked_sub(1)
            .and_then(|index| self.tokens.get(index))
            .map(|token| token.span);
    }

    fn peek_token(&self) -> Option<&Token> {
        self.tokens.get(self.cursor)
    }

    fn peek_kind(&self) -> Option<&TokenKind> {
        self.peek_token().map(|token| &token.kind)
    }

    fn next_token(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.cursor).cloned()?;
        self.cursor += 1;
        self.last_span = Some(token.span);
        Some(token)
    }

    fn peek_matches(&self, predicate: impl FnOnce(&TokenKind) -> bool) -> bool {
        self.peek_token()
            .map(|token| predicate(&token.kind))
            .unwrap_or(false)
    }

    fn error(&self, expected: &'static str) -> ParseError {
        let span = self.last_span.unwrap_or_default();

        match self.peek_token() {
            Some(token) => ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: expected,
                    found: token.kind.clone(),
                },
                span: token.span,
            },
            None => ParseError {
                kind: ParseErrorKind::UnexpectedEnd { expected },
                span,
            },
        }
    }
}

trait Parser {
    type Output;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError>;
}

fn try_parse<P>(parser: P, state: &mut ParserState) -> Option<P::Output>
where
    P: Parser,
{
    let checkpoint = state.checkpoint();
    match parser.parse(state) {
        Ok(output) => Some(output),
        Err(_) => {
            state.rewind(checkpoint);
            None
        }
    }
}

#[derive(Clone, Copy)]
struct TokenParser<F> {
    predicate: F,
    expected: &'static str,
}

impl<F> TokenParser<F>
where
    F: FnOnce(&TokenKind) -> bool,
{
    fn new(predicate: F, expected: &'static str) -> TokenParser<F> {
        Self {
            predicate,
            expected,
        }
    }
}

impl<F> Parser for TokenParser<F>
where
    F: FnOnce(&TokenKind) -> bool,
{
    type Output = Token;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        match state.next_token() {
            Some(token) if (self.predicate)(&token.kind) => Ok(token),
            Some(token) => Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: self.expected,
                    found: token.kind,
                },
                span: token.span,
            }),
            None => Err(state.error(self.expected)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CompUnitParser;

#[derive(Debug, Clone, Copy, Default)]
struct DeclParser;

#[derive(Debug, Clone, Copy, Default)]
struct ConstDeclParser;

#[derive(Debug, Clone, Copy, Default)]
struct ConstDefParser;

#[derive(Debug, Clone, Copy, Default)]
struct VarDeclParser;

#[derive(Debug, Clone, Copy, Default)]
struct VarDefParser;

#[derive(Debug, Clone, Copy, Default)]
struct DeclaratorParser;

#[derive(Debug, Clone, Copy, Default)]
struct PointerDeclaratorParser;

#[derive(Debug, Clone, Copy, Default)]
struct ArrayDeclaratorParser;

#[derive(Debug, Clone, Copy, Default)]
struct PrimaryDeclaratorParser;

#[derive(Debug, Clone, Copy, Default)]
struct BTypeParser;

#[derive(Debug, Clone, Copy, Default)]
struct FuncTypeParser;

#[derive(Debug, Clone, Copy, Default)]
struct FuncDefParser;

#[derive(Debug, Clone, Copy, Default)]
struct FuncParamsParser;

#[derive(Debug, Clone, Copy, Default)]
struct FuncParamParser;

#[derive(Debug, Clone, Copy, Default)]
struct IdentifierParser;

#[derive(Debug, Clone, Copy, Default)]
struct BlockParser;

#[derive(Debug, Clone, Copy, Default)]
struct BlockItemParser;

#[derive(Debug, Clone, Copy, Default)]
struct StmtParser;

#[derive(Debug, Clone, Copy, Default)]
struct IfParser;

#[derive(Debug, Clone, Copy, Default)]
struct WhileParser;

#[derive(Debug, Clone, Copy, Default)]
struct ExpressionParser;

#[derive(Debug, Clone, Copy)]
struct BinaryExpressionParser {
    min_precedence: u8,
}

#[derive(Debug, Clone, Copy, Default)]
struct UnaryExpressionParser;

#[derive(Debug, Clone, Copy, Default)]
struct PostfixExpressionParser;

#[derive(Debug, Clone)]
struct CallExpressionParser {
    callee: Expr,
}

#[derive(Debug, Clone)]
struct IndexExpressionParser {
    base: Expr,
}

#[derive(Debug, Clone, Copy, Default)]
struct PrimaryExpressionParser;

impl BinaryExpressionParser {
    fn new(min_precedence: u8) -> Self {
        Self { min_precedence }
    }
}

impl CallExpressionParser {
    fn new(callee: Expr) -> Self {
        Self { callee }
    }
}

impl IndexExpressionParser {
    fn new(base: Expr) -> Self {
        Self { base }
    }
}

impl Parser for CompUnitParser {
    type Output = CompUnit;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let mut items = Vec::new();

        while state.peek_token().is_some() {
            let item = if let Some(func) = try_parse(FuncDefParser, state) {
                CompUnitItem::FuncDef(func)
            } else if let Some(decl) = try_parse(DeclParser, state) {
                CompUnitItem::Decl(decl)
            } else {
                return Err(state.error("declaration or function definition"));
            };
            items.push(item);
        }

        let err = state.error("declaration or function");
        let Some(start) = items.first() else {
            return Err(err);
        };
        let Some(end) = items.last() else {
            return Err(err);
        };

        Ok(CompUnit {
            span: Span {
                start: start.span().start,
                end: end.span().end
            },
            items,
        })
    }
}

impl Parser for DeclParser {
    type Output = Decl;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if state.peek_matches(|kind| matches!(kind, TokenKind::KwConst)) {
            Ok(Decl::Const(ConstDeclParser.parse(state)?))
        } else {
            Ok(Decl::Var(VarDeclParser.parse(state)?))
        }
    }
}

impl Parser for ConstDeclParser {
    type Output = ConstDecl;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let start =
            TokenParser::new(|kind| matches!(kind, TokenKind::KwConst), "`const`").parse(state)?;

        let btype = BTypeParser.parse(state)?;
        let mut defs = vec![ConstDefParser.parse(state)?];

        while state.peek_matches(|kind| matches!(kind, TokenKind::Comma)) {
            state.next_token();
            defs.push(ConstDefParser.parse(state)?);
        }

        let semicolon =
            TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`").parse(state)?;

        Ok(ConstDecl {
            btype,
            defs,
            span: Span {
                start: start.span.start,
                end: semicolon.span.end,
            },
        })
    }
}

impl Parser for ConstDefParser {
    type Output = ConstDef;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let declarator = DeclaratorParser.parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::Assign), "`=`").parse(state)?;
        let init = BinaryExpressionParser::new(BinaryOp::Assign.precedence()).parse(state)?;
        let end = init.span.end;

        Ok(ConstDef {
            init,
            span: Span {
                start: declarator.span().start,
                end,
            },
            declarator: declarator,
        })
    }
}

impl Parser for VarDeclParser {
    type Output = VarDecl;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let btype = BTypeParser.parse(state)?;
        let start = btype.span.start;
        let mut defs = vec![VarDefParser.parse(state)?];

        while state.peek_matches(|kind| matches!(kind, TokenKind::Comma)) {
            state.next_token();
            defs.push(VarDefParser.parse(state)?);
        }

        let semicolon =
            TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`").parse(state)?;

        Ok(VarDecl {
            btype,
            defs,
            span: Span {
                start,
                end: semicolon.span.end,
            },
        })
    }
}

impl Parser for VarDefParser {
    type Output = VarDef;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let declarator = DeclaratorParser.parse(state)?;
        let init = if state.peek_matches(|kind| matches!(kind, TokenKind::Assign)) {
            state.next_token();
            Some(BinaryExpressionParser::new(BinaryOp::Assign.precedence()).parse(state)?)
        } else {
            None
        };

        let end = if let Some(expr) = &init {
            expr.span.end
        } else {
            declarator.span().end
        };

        Ok(VarDef {
            init,
            span: Span {
                start: declarator.span().start,
                end,
            },
            declarator: declarator,
        })
    }
}

impl Parser for DeclaratorParser {
    type Output = Declarator;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        PointerDeclaratorParser.parse(state)
    }
}

impl Parser for PointerDeclaratorParser {
    type Output = Declarator;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if state.peek_matches(|kind| matches!(kind, TokenKind::Star)) {
            let star =
                TokenParser::new(|kind| matches!(kind, TokenKind::Star), "`*`").parse(state)?;
            let mut declarator = PointerDeclaratorParser.parse(state)?;
            declarator.ops.push(DeclaratorOp::Pointer {
                start: star.span.start,
            });
            Ok(declarator)
        } else {
            ArrayDeclaratorParser.parse(state)
        }
    }
}

impl Parser for ArrayDeclaratorParser {
    type Output = Declarator;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let mut declarator = PrimaryDeclaratorParser.parse(state)?;

        while state.peek_matches(|kind| matches!(kind, TokenKind::LBracket)) {
            state.next_token();
            if let Some(close) = try_parse(
                TokenParser::new(|kind| matches!(kind, TokenKind::RBracket), "`]`"),
                state,
            ) {
                declarator.ops.push(DeclaratorOp::Array {
                    length: None,
                    end: close.span.end,
                });
                continue;
            }
            let length = ExpressionParser.parse(state)?;
            let close =
                TokenParser::new(|kind| matches!(kind, TokenKind::RBracket), "`]`").parse(state)?;
            declarator.ops.push(DeclaratorOp::Array {
                length: Some(length),
                end: close.span.end,
            });
        }

        Ok(declarator)
    }
}

impl Parser for PrimaryDeclaratorParser {
    type Output = Declarator;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if let Some(ident) = try_parse(IdentifierParser, state) {
            Ok(Declarator {
                ident,
                ops: Vec::new(),
            })
        } else if state.peek_matches(|kind| matches!(kind, TokenKind::LParen)) {
            state.next_token();
            let declarator = PointerDeclaratorParser.parse(state)?;
            TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;
            Ok(declarator)
        } else {
            Err(state.error("identifier or `(`"))
        }
    }
}

impl Parser for BTypeParser {
    type Output = BType;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let token = TokenParser::new(
            |kind| matches!(kind, TokenKind::KwInt | TokenKind::KwBool),
            "type",
        )
        .parse(state)?;

        match token.kind {
            TokenKind::KwInt => Ok(BType {
                kind: BTypeKind::Int,
                span: token.span,
            }),
            TokenKind::KwBool => Ok(BType {
                kind: BTypeKind::Bool,
                span: token.span,
            }),
            found => Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: "type",
                    found,
                },
                span: token.span,
            }),
        }
    }
}

impl Parser for FuncTypeParser {
    type Output = BType;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let token = TokenParser::new(
            |kind| {
                matches!(
                    kind,
                    TokenKind::KwInt | TokenKind::KwBool | TokenKind::KwVoid
                )
            },
            "function type",
        )
        .parse(state)?;

        match token.kind {
            TokenKind::KwInt => Ok(BType {
                kind: BTypeKind::Int,
                span: token.span,
            }),
            TokenKind::KwBool => Ok(BType {
                kind: BTypeKind::Bool,
                span: token.span,
            }),
            TokenKind::KwVoid => Ok(BType {
                kind: BTypeKind::Void,
                span: token.span,
            }),
            found => Err(ParseError {
                kind: ParseErrorKind::UnexpectedToken {
                    expected: "function type",
                    found,
                },
                span: token.span,
            }),
        }
    }
}

impl Parser for FuncDefParser {
    type Output = FuncDef;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let return_type = FuncTypeParser.parse(state)?;
        let start = return_type.span.start;
        let ident = IdentifierParser.parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::LParen), "`(`").parse(state)?;
        let params = if state.peek_matches(|kind| matches!(kind, TokenKind::RParen)) {
            Vec::new()
        } else {
            FuncParamsParser.parse(state)?
        };
        TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;
        let body = BlockParser.parse(state)?;

        Ok(FuncDef {
            return_type,
            name: ident.name,
            params,
            span: Span {
                start,
                end: body.span.end,
            },
            body,
        })
    }
}

impl Parser for FuncParamsParser {
    type Output = Vec<FuncParam>;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let mut params = vec![FuncParamParser.parse(state)?];

        while state.peek_matches(|kind| matches!(kind, TokenKind::Comma)) {
            state.next_token();
            params.push(FuncParamParser.parse(state)?);
        }

        Ok(params)
    }
}

impl Parser for FuncParamParser {
    type Output = FuncParam;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let btype = BTypeParser.parse(state)?;
        let start = btype.span.start;
        let declarator = DeclaratorParser.parse(state)?;

        Ok(FuncParam {
            btype,
            declarator: declarator.clone(),
            span: Span {
                start,
                end: declarator.span().end,
            },
        })
    }
}

impl Parser for IdentifierParser {
    type Output = Ident;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        match state.peek_token() {
            Some(Token {
                kind: TokenKind::Identifier(name),
                span,
            }) => {
                let name = name.clone();
                let span = span.clone();
                state.next_token();
                Ok(Ident { name, span })
            }
            _ => Err(state.error("identifier")),
        }
    }
}

impl Parser for BlockParser {
    type Output = Block;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let open =
            TokenParser::new(|kind| matches!(kind, TokenKind::LBrace), "`{`").parse(state)?;
        let mut items = Vec::new();

        while !state.peek_matches(|kind| matches!(kind, TokenKind::RBrace)) {
            if state.peek_token().is_none() {
                return Err(state.error("`}`"));
            }
            items.push(BlockItemParser.parse(state)?);
        }

        let close =
            TokenParser::new(|kind| matches!(kind, TokenKind::RBrace), "`}`").parse(state)?;

        Ok(Block {
            items,
            span: Span {
                start: open.span.start,
                end: close.span.end,
            },
        })
    }
}

impl Parser for BlockItemParser {
    type Output = BlockItem;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if let Some(decl) = try_parse(DeclParser, state) {
            Ok(BlockItem::Decl(decl))
        } else if let Some(stmt) = try_parse(StmtParser, state) {
            Ok(BlockItem::Stmt(stmt))
        } else {
            Err(state.error("declaration or statement"))
        }
    }
}

impl Parser for StmtParser {
    type Output = Stmt;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        match state.peek_kind() {
            Some(TokenKind::LBrace) => {
                let block = BlockParser.parse(state)?;
                Ok(Stmt {
                    span: block.span,
                    kind: StmtKind::Block(block),
                })
            }
            Some(TokenKind::KwIf) => IfParser.parse(state),
            Some(TokenKind::KwWhile) => WhileParser.parse(state),
            Some(TokenKind::KwBreak) => {
                let keyword =
                    TokenParser::new(|kind| matches!(kind, TokenKind::KwBreak), "`break`")
                        .parse(state)?;
                let semicolon =
                    TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`")
                        .parse(state)?;
                Ok(Stmt {
                    kind: StmtKind::Break,
                    span: Span {
                        start: keyword.span.start,
                        end: semicolon.span.end,
                    },
                })
            }
            Some(TokenKind::KwContinue) => {
                let keyword =
                    TokenParser::new(|kind| matches!(kind, TokenKind::KwContinue), "`continue`")
                        .parse(state)?;
                let semicolon =
                    TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`")
                        .parse(state)?;
                Ok(Stmt {
                    kind: StmtKind::Continue,
                    span: Span {
                        start: keyword.span.start,
                        end: semicolon.span.end,
                    },
                })
            }
            Some(TokenKind::KwReturn) => {
                let keyword =
                    TokenParser::new(|kind| matches!(kind, TokenKind::KwReturn), "`return`")
                        .parse(state)?;
                let value = if state.peek_matches(|kind| matches!(kind, TokenKind::Semicolon)) {
                    None
                } else {
                    Some(ExpressionParser.parse(state)?)
                };
                let semicolon =
                    TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`")
                        .parse(state)?;

                Ok(Stmt {
                    kind: StmtKind::Return(value),
                    span: Span {
                        start: keyword.span.start,
                        end: semicolon.span.end,
                    },
                })
            }
            Some(TokenKind::Semicolon) => {
                let semicolon =
                    TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`")
                        .parse(state)?;
                Ok(Stmt {
                    span: semicolon.span,
                    kind: StmtKind::Expr(None),
                })
            }
            _ => {
                let expr = ExpressionParser.parse(state)?;
                let semicolon =
                    TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`")
                        .parse(state)?;

                Ok(Stmt {
                    span: Span {
                        start: expr.span.start,
                        end: semicolon.span.end,
                    },
                    kind: StmtKind::Expr(Some(expr)),
                })
            }
        }
    }
}

impl Parser for IfParser {
    type Output = Stmt;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let keyword =
            TokenParser::new(|kind| matches!(kind, TokenKind::KwIf), "`if`").parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::LParen), "`(`").parse(state)?;
        let condition = ExpressionParser.parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;
        let then_branch = Box::new(StmtParser.parse(state)?);
        let else_branch = if state.peek_matches(|kind| matches!(kind, TokenKind::KwElse)) {
            state.next_token();
            Some(Box::new(StmtParser.parse(state)?))
        } else {
            None
        };
        let end = if let Some(stmt) = &else_branch {
            stmt.span.end
        } else {
            then_branch.span.end
        };

        Ok(Stmt {
            span: Span {
                start: keyword.span.start,
                end,
            },
            kind: StmtKind::If {
                condition,
                then_branch,
                else_branch,
            },
        })
    }
}

impl Parser for WhileParser {
    type Output = Stmt;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let keyword =
            TokenParser::new(|kind| matches!(kind, TokenKind::KwWhile), "`while`").parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::LParen), "`(`").parse(state)?;
        let condition = ExpressionParser.parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;
        let body = Box::new(StmtParser.parse(state)?);

        Ok(Stmt {
            span: Span {
                start: keyword.span.start,
                end: body.span.end,
            },
            kind: StmtKind::While { condition, body },
        })
    }
}

impl Parser for ExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        BinaryExpressionParser::new(1).parse(state)
    }
}

impl Parser for BinaryExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let mut lhs = UnaryExpressionParser.parse(state)?;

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
            let rhs = BinaryExpressionParser::new(next_min_precedence).parse(state)?;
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

impl Parser for UnaryExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if let Some(token) = state.peek_token() {
            if let Some(op) = UnaryOp::from_token_kind(&token.kind) {
                let start = token.span.start;
                state.next_token();
                let operand = UnaryExpressionParser.parse(state)?;
                let span = Span {
                    start,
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

        PostfixExpressionParser.parse(state)
    }
}

impl Parser for PostfixExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let mut expr = PrimaryExpressionParser.parse(state)?;

        loop {
            expr = match state.peek_kind() {
                Some(TokenKind::LParen) => CallExpressionParser::new(expr).parse(state)?,
                Some(TokenKind::LBracket) => IndexExpressionParser::new(expr).parse(state)?,
                _ => break,
            };
        }

        Ok(expr)
    }
}

impl Parser for CallExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        TokenParser::new(|kind| matches!(kind, TokenKind::LParen), "`(`").parse(state)?;
        let (args, close) = if let Some(close) = try_parse(
            TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`"),
            state,
        ) {
            (Vec::new(), close)
        } else {
            let mut args = Vec::new();

            let close = loop {
                args.push(BinaryExpressionParser::new(BinaryOp::Assign.precedence()).parse(state)?);

                let token = TokenParser::new(
                    |kind| matches!(kind, TokenKind::Comma | TokenKind::RParen),
                    "`,` or `)`",
                )
                .parse(state)?;
                if matches!(token.kind, TokenKind::RParen) {
                    break token;
                }
            };

            (args, close)
        };
        let span = Span {
            start: self.callee.span.start,
            end: close.span.end,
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

impl Parser for IndexExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        TokenParser::new(|kind| matches!(kind, TokenKind::LBracket), "`[`").parse(state)?;
        let index = ExpressionParser.parse(state)?;
        let close =
            TokenParser::new(|kind| matches!(kind, TokenKind::RBracket), "`]`").parse(state)?;
        let span = Span {
            start: self.base.span.start,
            end: close.span.end,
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

impl Parser for PrimaryExpressionParser {
    type Output = Expr;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let Some(token) = state.next_token() else {
            return Err(state.error("expression"));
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
                let mut expr = ExpressionParser.parse(state)?;
                let close = TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`")
                    .parse(state)?;
                expr.span = Span {
                    start: token.span.start,
                    end: close.span.end,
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
    use super::{
        CompUnitParser, ExpressionParser, FuncParamParser, ParseError, ParseErrorKind, Parser,
        ParserState, StmtParser, VarDeclParser,
    };
    use crate::frontend::ast::{
        BTypeKind, BinaryOp, BlockItem, CompUnitItem, Decl, DeclaratorOp, Expr,
        ExprKind, Stmt, StmtKind, UnaryOp,
    };
    use crate::frontend::lexer::Lexer;
    use crate::frontend::token::{Token, TokenKind};

    fn parse_complete_expression(tokens: Vec<Token>) -> Result<Expr, ParseError> {
        let mut state = ParserState::new(tokens);
        let expr = ExpressionParser.parse(&mut state)?;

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
    fn parser_trait_gives_unified_interface() {
        let tokens = Lexer::tokenize("1 + 2").unwrap();
        let mut state = ParserState::new(tokens);

        let expr = ExpressionParser.parse(&mut state).unwrap();

        assert!(matches!(
            expr.kind,
            ExprKind::Binary {
                op: BinaryOp::Add,
                ..
            }
        ));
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
                expected: "`,` or `)`"
            }
        );
    }

    #[test]
    fn parser_can_stop_after_one_expression() {
        let tokens = Lexer::tokenize("foo(1) + bar[0] || baz").unwrap();
        let mut state = ParserState::new(tokens);
        let expr = ExpressionParser.parse(&mut state).unwrap();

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
    fn keep_decl_initializer_commas_outside_initializer_expression() {
        let tokens = Lexer::tokenize("int a = 1, b = 2;").unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Var(decl)) => {
                assert_eq!(decl.defs.len(), 2);
                assert!(matches!(
                    decl.defs[0].init.as_ref().map(|expr| &expr.kind),
                    Some(ExprKind::IntLiteral(value)) if value == "1"
                ));
                assert!(matches!(
                    decl.defs[1].init.as_ref().map(|expr| &expr.kind),
                    Some(ExprKind::IntLiteral(value)) if value == "2"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_array_var_definitions_with_dimensions() {
        let tokens = Lexer::tokenize("int values[10], matrix[rows + 1][2] = seed;").unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Var(decl)) => {
                assert_eq!(decl.defs.len(), 2);
                assert_eq!(decl.defs[0].declarator.ident.name, "values");
                assert!(matches!(
                    decl.defs[0].declarator.ops.as_slice(),
                    [DeclaratorOp::Array {
                        length: Some(Expr {
                            kind: ExprKind::IntLiteral(value),
                            ..
                        }),
                        ..
                    }] if value == "10"
                ));
                assert_eq!(decl.defs[1].declarator.ident.name, "matrix");
                assert!(matches!(
                    decl.defs[1].declarator.ops.as_slice(),
                    [
                        DeclaratorOp::Array {
                            length: Some(Expr {
                                kind: ExprKind::Binary {
                                    op: BinaryOp::Add,
                                    ..
                                },
                                ..
                            }),
                            ..
                        },
                        DeclaratorOp::Array {
                            length: Some(Expr {
                                kind: ExprKind::IntLiteral(value),
                                ..
                            }),
                            ..
                        }
                    ] if value == "2"
                ));
                assert!(matches!(
                    decl.defs[1].init.as_ref().map(|expr| &expr.kind),
                    Some(ExprKind::Identifier(name)) if name == "seed"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_pointer_and_array_declarator_precedence() {
        let tokens = Lexer::tokenize("int *values[10], (*matrix)[2];").unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Var(decl)) => {
                assert_eq!(decl.defs.len(), 2);
                assert_eq!(decl.defs[0].declarator.ident.name, "values");
                assert!(matches!(
                    decl.defs[0].declarator.ops.as_slice(),
                    [
                        DeclaratorOp::Array {
                            length: Some(Expr {
                                kind: ExprKind::IntLiteral(value),
                                ..
                            }),
                            ..
                        },
                        DeclaratorOp::Pointer { .. }
                    ] if value == "10"
                ));
                assert_eq!(decl.defs[1].declarator.ident.name, "matrix");
                assert!(matches!(
                    decl.defs[1].declarator.ops.as_slice(),
                    [
                        DeclaratorOp::Pointer { .. },
                        DeclaratorOp::Array {
                            length: Some(Expr {
                                kind: ExprKind::IntLiteral(value),
                                ..
                            }),
                            ..
                        }
                    ] if value == "2"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_const_array_definition_with_initializer() {
        let tokens = Lexer::tokenize("const int mask[8] = value;").unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Const(decl)) => {
                assert_eq!(decl.defs.len(), 1);
                assert_eq!(decl.defs[0].declarator.ident.name, "mask");
                assert!(matches!(
                    decl.defs[0].declarator.ops.as_slice(),
                    [DeclaratorOp::Array {
                        length: Some(Expr {
                            kind: ExprKind::IntLiteral(value),
                            ..
                        }),
                        ..
                    }] if value == "8"
                ));
                assert!(matches!(
                    decl.defs[0].init.kind,
                    ExprKind::Identifier(ref name) if name == "value"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_function_params_with_unsized_outer_array_dimensions() {
        let tokens =
            Lexer::tokenize("int sum(int values[], int matrix[][2]) { return values[0]; }")
                .unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();

        match &unit.items[0] {
            CompUnitItem::FuncDef(func) => {
                assert_eq!(func.params.len(), 2);
                assert_eq!(func.params[0].declarator.ident.name, "values");
                assert!(matches!(
                    func.params[0].declarator.ops.as_slice(),
                    [DeclaratorOp::Array { length: None, .. }]
                ));
                assert_eq!(func.params[1].declarator.ident.name, "matrix");
                assert!(matches!(
                    func.params[1].declarator.ops.as_slice(),
                    [
                        DeclaratorOp::Array {
                            length: None,
                            ..
                        },
                        DeclaratorOp::Array {
                            length: Some(Expr {
                                kind: ExprKind::IntLiteral(value),
                                ..
                            }),
                            ..
                        }
                    ] if value == "2"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_unsized_array_declarators_outside_params() {
        let tokens = Lexer::tokenize("int values[];").unwrap();
        let mut state = ParserState::new(tokens);

        let decl = VarDeclParser.parse(&mut state).unwrap();

        assert_eq!(decl.defs[0].declarator.ident.name, "values");
        assert!(matches!(
            decl.defs[0].declarator.ops.as_slice(),
            [DeclaratorOp::Array { length: None, .. }]
        ));
    }

    #[test]
    fn parse_unsized_non_outer_param_dimensions() {
        let tokens = Lexer::tokenize("int matrix[2][]").unwrap();
        let mut state = ParserState::new(tokens);

        let param = FuncParamParser.parse(&mut state).unwrap();

        assert_eq!(param.declarator.ident.name, "matrix");
        assert!(matches!(
            param.declarator.ops.as_slice(),
            [
                DeclaratorOp::Array {
                    length: Some(Expr {
                        kind: ExprKind::IntLiteral(value),
                        ..
                    }),
                    ..
                },
                DeclaratorOp::Array { length: None, .. }
            ] if value == "2"
        ));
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

    #[test]
    fn parse_translation_unit_with_decls_and_functions() {
        let tokens = Lexer::tokenize(
            "const int limit = 3; int counter = 0; int add(int lhs, int rhs) { return lhs + rhs; }",
        )
        .unwrap();
        let mut state = ParserState::new(tokens);

        let unit = CompUnitParser.parse(&mut state).unwrap();
        let items = &unit.items;

        assert_eq!(items.len(), 3);
        assert!(matches!(items[0], CompUnitItem::Decl(Decl::Const(_))));
        assert!(matches!(items[1], CompUnitItem::Decl(Decl::Var(_))));
        match &items[2] {
            CompUnitItem::FuncDef(func) => {
                assert_eq!(func.return_type.kind, BTypeKind::Int);
                assert_eq!(func.name, "add");
                assert_eq!(func.params.len(), 2);
            }
            other => panic!("unexpected item: {other:?}"),
        }
        assert!(state.peek_token().is_none());
    }

    #[test]
    fn parse_if_else_and_return_statements() {
        let tokens = Lexer::tokenize("if (flag) return 1; else return 0;").unwrap();
        let mut state = ParserState::new(tokens);

        let stmt = StmtParser.parse(&mut state).unwrap();

        match stmt.kind {
            StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                assert!(matches!(condition.kind, ExprKind::Identifier(ref name) if name == "flag"));
                assert!(matches!(then_branch.kind, StmtKind::Return(Some(_))));
                assert!(matches!(
                    else_branch.as_deref().map(|stmt| &stmt.kind),
                    Some(StmtKind::Return(Some(_)))
                ));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parse_assignment_as_expression_statement() {
        let tokens = Lexer::tokenize("arr[i] = foo(1);").unwrap();
        let mut state = ParserState::new(tokens);

        let stmt = StmtParser.parse(&mut state).unwrap();

        match stmt.kind {
            StmtKind::Expr(Some(expr)) => match expr.kind {
                ExprKind::Binary {
                    op: BinaryOp::Assign,
                    lhs,
                    rhs,
                } => {
                    assert!(matches!(lhs.kind, ExprKind::Index { .. }));
                    assert!(matches!(rhs.kind, ExprKind::Call { .. }));
                }
                other => panic!("unexpected expression: {other:?}"),
            },
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn fall_back_to_expression_statement_when_assignment_probe_fails() {
        let tokens = Lexer::tokenize("arr[i] + 1;").unwrap();
        let mut state = ParserState::new(tokens);

        let stmt = StmtParser.parse(&mut state).unwrap();

        match stmt.kind {
            StmtKind::Expr(Some(expr)) => {
                assert!(matches!(
                    expr.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Add,
                        ..
                    }
                ));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parse_block_items_mixing_decls_and_statements() {
        let tokens = Lexer::tokenize("{ int x = 1; x = x + 1; return x; }").unwrap();
        let mut state = ParserState::new(tokens);

        let block = super::BlockParser.parse(&mut state).unwrap();

        assert_eq!(block.items.len(), 3);
        assert!(matches!(block.items[0], BlockItem::Decl(Decl::Var(_))));
        assert!(matches!(
            block.items[1],
            BlockItem::Stmt(Stmt {
                kind: StmtKind::Expr(Some(Expr {
                    kind: ExprKind::Binary {
                        op: BinaryOp::Assign,
                        ..
                    },
                    ..
                })),
                ..
            })
        ));
        assert!(matches!(
            block.items[2],
            BlockItem::Stmt(Stmt {
                kind: StmtKind::Return(Some(_)),
                ..
            })
        ));
    }
}
