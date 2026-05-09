use std::fmt;

use crate::frontend::ast::{
    Associativity, BType, BTypeKind, BinaryOp, Block, BlockItem, CompUnit, CompUnitItem, ConstDecl,
    ConstDef, Decl, Declarator, DeclaratorOp, Expr, ExprKind, FuncDecl, FuncDef, FuncParam, Ident,
    InitVal, Stmt, StmtKind, UnaryOp, VarDecl, VarDef,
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

fn try_parse_or_record<P>(
    parser: P,
    state: &mut ParserState,
    best_error: &mut Option<ParseError>,
) -> Option<P::Output>
where
    P: Parser,
{
    let checkpoint = state.checkpoint();
    match parser.parse(state) {
        Ok(output) => Some(output),
        Err(error) => {
            record_parse_error(best_error, error);
            state.rewind(checkpoint);
            None
        }
    }
}

fn record_parse_error(best_error: &mut Option<ParseError>, error: ParseError) {
    let should_replace = best_error
        .as_ref()
        .map(|best| parse_error_rank(&error) >= parse_error_rank(best))
        .unwrap_or(true);

    if should_replace {
        *best_error = Some(error);
    }
}

fn parse_error_rank(error: &ParseError) -> (usize, u8) {
    match error.kind {
        ParseErrorKind::UnexpectedEnd { .. } => (error.span.end.byte, 1),
        ParseErrorKind::UnexpectedToken { .. } => (error.span.start.byte, 0),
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
struct InitValParser;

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
struct FuncDeclParser;

#[derive(Debug, Clone, Copy, Default)]
struct FuncHeaderParser;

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
            let mut best_error = None;
            let item = if let Some(func) =
                try_parse_or_record(FuncDefParser, state, &mut best_error)
            {
                CompUnitItem::FuncDef(func)
            } else if let Some(func) = try_parse_or_record(FuncDeclParser, state, &mut best_error) {
                CompUnitItem::FuncDecl(func)
            } else if let Some(decl) = try_parse_or_record(DeclParser, state, &mut best_error) {
                CompUnitItem::Decl(decl)
            } else {
                return Err(best_error.unwrap_or_else(|| state.error("declaration or function")));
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
                end: end.span().end,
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
        let init = InitValParser.parse(state)?;
        let end = init.span().end;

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
            Some(InitValParser.parse(state)?)
        } else {
            None
        };

        let end = if let Some(expr) = &init {
            expr.span().end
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

impl Parser for InitValParser {
    type Output = InitVal;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        if state.peek_matches(|kind| matches!(kind, TokenKind::LBrace)) {
            let open =
                TokenParser::new(|kind| matches!(kind, TokenKind::LBrace), "`{`").parse(state)?;
            let mut items = Vec::new();
            let close = if let Some(close) = try_parse(
                TokenParser::new(|kind| matches!(kind, TokenKind::RBrace), "`}`"),
                state,
            ) {
                close
            } else {
                loop {
                    items.push(InitValParser.parse(state)?);
                    let token = TokenParser::new(
                        |kind| matches!(kind, TokenKind::Comma | TokenKind::RBrace),
                        "`,` or `}`",
                    )
                    .parse(state)?;
                    if matches!(token.kind, TokenKind::RBrace) {
                        break token;
                    }
                    if let Some(close) = try_parse(
                        TokenParser::new(|kind| matches!(kind, TokenKind::RBrace), "`}`"),
                        state,
                    ) {
                        break close;
                    }
                }
            };

            Ok(InitVal::List {
                items,
                span: Span {
                    start: open.span.start,
                    end: close.span.end,
                },
            })
        } else {
            BinaryExpressionParser::new(BinaryOp::Assign.precedence())
                .parse(state)
                .map(InitVal::Expr)
        }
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
        if state.peek_matches(|kind| matches!(kind, TokenKind::LParen)) {
            state.next_token();
            let declarator = PointerDeclaratorParser.parse(state)?;
            TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;
            Ok(declarator)
        } else {
            let ident = IdentifierParser.parse(state)?;
            Ok(Declarator {
                ident,
                ops: Vec::new(),
            })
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
        let header = FuncHeaderParser.parse(state)?;
        let body = BlockParser.parse(state)?;

        Ok(FuncDef { decl: header, body })
    }
}

impl Parser for FuncDeclParser {
    type Output = FuncDecl;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let header = FuncHeaderParser.parse(state)?;
        let semicolon =
            TokenParser::new(|kind| matches!(kind, TokenKind::Semicolon), "`;`").parse(state)?;

        Ok(FuncDecl {
            return_type: header.return_type,
            name: header.name,
            params: header.params,
            span: Span {
                start: header.span.start,
                end: semicolon.span.end,
            },
        })
    }
}

impl Parser for FuncHeaderParser {
    type Output = FuncDecl;

    fn parse(self, state: &mut ParserState) -> Result<Self::Output, ParseError> {
        let return_type = FuncTypeParser.parse(state)?;
        let start = return_type.span.start;
        let ident = IdentifierParser.parse(state)?;
        TokenParser::new(|kind| matches!(kind, TokenKind::LParen), "`(`").parse(state)?;
        let params = try_parse(FuncParamsParser, state).unwrap_or_default();
        let close =
            TokenParser::new(|kind| matches!(kind, TokenKind::RParen), "`)`").parse(state)?;

        Ok(FuncDecl {
            return_type,
            name: ident.name,
            params,
            span: Span {
                start,
                end: close.span.end,
            },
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
        let mut best_error = None;
        if let Some(decl) = try_parse_or_record(DeclParser, state, &mut best_error) {
            Ok(BlockItem::Decl(decl))
        } else if let Some(stmt) = try_parse_or_record(StmtParser, state, &mut best_error) {
            Ok(BlockItem::Stmt(stmt))
        } else {
            Err(best_error.unwrap_or_else(|| state.error("declaration or statement")))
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
pub(crate) mod test_support {
    use super::{
        BlockParser, ExpressionParser, FuncParamParser, ParseError, ParseErrorKind, Parser,
        ParserState, StmtParser, VarDeclParser,
    };
    use crate::frontend::ast::{Block, CompUnit, Expr, FuncParam, Stmt, VarDecl};

    fn tokenize(source: &str) -> Result<Vec<crate::frontend::token::Token>, ParseError> {
        crate::frontend::lexer::Lexer::tokenize(source).map_err(|error| ParseError {
            kind: ParseErrorKind::UnexpectedToken {
                expected: "tokenizable input",
                found: crate::frontend::token::TokenKind::Identifier(error.to_string()),
            },
            span: error.span,
        })
    }

    pub(crate) fn parse_complete_expression(source: &str) -> Result<Expr, ParseError> {
        let tokens = tokenize(source)?;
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

    pub(crate) fn parse_comp_unit_from_source(source: &str) -> Result<CompUnit, ParseError> {
        super::parse_comp_unit(tokenize(source)?)
    }

    pub(crate) fn parse_var_decl(source: &str) -> Result<VarDecl, ParseError> {
        let tokens = tokenize(source)?;
        let mut state = ParserState::new(tokens);
        VarDeclParser.parse(&mut state)
    }

    pub(crate) fn parse_func_param(source: &str) -> Result<FuncParam, ParseError> {
        let tokens = tokenize(source)?;
        let mut state = ParserState::new(tokens);
        FuncParamParser.parse(&mut state)
    }

    pub(crate) fn parse_stmt(source: &str) -> Result<Stmt, ParseError> {
        let tokens = tokenize(source)?;
        let mut state = ParserState::new(tokens);
        StmtParser.parse(&mut state)
    }

    pub(crate) fn parse_block(source: &str) -> Result<Block, ParseError> {
        let tokens = tokenize(source)?;
        let mut state = ParserState::new(tokens);
        BlockParser.parse(&mut state)
    }
}
