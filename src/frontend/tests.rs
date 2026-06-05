mod token_tests {
    use super::super::token::{SourcePos, Span, Token, TokenKind};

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

mod ast_tests {
    use super::super::ast::{
        Associativity, BType, BTypeKind, BinaryOp, Block, BlockItem, CompUnit, CompUnitItem, Expr,
        ExprKind, FuncDecl, FuncDef, Stmt, StmtKind, UnaryOp,
    };
    use super::super::token::{Span, TokenKind};

    #[test]
    fn display_frontend_types() {
        assert_eq!(
            BType {
                kind: BTypeKind::Int,
                span: Span::default(),
            }
            .to_string(),
            "int"
        );
        assert_eq!(
            BType {
                kind: BTypeKind::Bool,
                span: Span::default(),
            }
            .to_string(),
            "bool"
        );
        assert_eq!(
            BType {
                kind: BTypeKind::Void,
                span: Span::default(),
            }
            .to_string(),
            "void"
        );
    }

    #[test]
    fn map_unary_operators_from_tokens() {
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Plus),
            Some(UnaryOp::Positive)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Minus),
            Some(UnaryOp::Negative)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Not),
            Some(UnaryOp::Not)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Ampersand),
            Some(UnaryOp::AddressOf)
        );
        assert_eq!(
            UnaryOp::from_token_kind(&TokenKind::Star),
            Some(UnaryOp::Deref)
        );
    }

    #[test]
    fn map_binary_operators_from_tokens() {
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Assign),
            Some(BinaryOp::Assign)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Comma),
            Some(BinaryOp::Comma)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Plus),
            Some(BinaryOp::Add)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::Eq),
            Some(BinaryOp::Equal)
        );
        assert_eq!(
            BinaryOp::from_token_kind(&TokenKind::AndAnd),
            Some(BinaryOp::LogicalAnd)
        );
        assert_eq!(BinaryOp::from_token_kind(&TokenKind::LParen), None);
    }

    #[test]
    fn order_binary_operator_precedence() {
        assert!(BinaryOp::Mul.precedence() > BinaryOp::Add.precedence());
        assert!(BinaryOp::Add.precedence() > BinaryOp::Less.precedence());
        assert!(BinaryOp::Less.precedence() > BinaryOp::Equal.precedence());
        assert!(BinaryOp::Equal.precedence() > BinaryOp::LogicalAnd.precedence());
        assert!(BinaryOp::LogicalAnd.precedence() > BinaryOp::LogicalOr.precedence());
        assert!(BinaryOp::LogicalOr.precedence() > BinaryOp::Assign.precedence());
        assert!(BinaryOp::Assign.precedence() > BinaryOp::Comma.precedence());
    }

    #[test]
    fn record_binary_operator_associativity() {
        assert_eq!(BinaryOp::Assign.associativity(), Associativity::Right);
        assert_eq!(BinaryOp::Comma.associativity(), Associativity::Left);
        assert_eq!(BinaryOp::Add.associativity(), Associativity::Left);
    }

    #[test]
    fn build_expression_tree_with_spans() {
        let span = Span::default();
        let expr = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr {
                    kind: ExprKind::Identifier("lhs".into()),
                    span,
                }),
                rhs: Box::new(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Negative,
                        operand: Box::new(Expr {
                            kind: ExprKind::IntLiteral("1".into()),
                            span,
                        }),
                    },
                    span,
                }),
            },
            span,
        };

        assert_eq!(expr.span, span);
        assert!(matches!(expr.kind, ExprKind::Binary { .. }));
    }

    #[test]
    fn build_statement_tree_with_spans() {
        let span = Span::default();
        let stmt = Stmt {
            kind: StmtKind::Return(Some(Expr {
                kind: ExprKind::IntLiteral("0".into()),
                span,
            })),
            span,
        };

        assert_eq!(stmt.span, span);
        assert!(matches!(stmt.kind, StmtKind::Return(Some(_))));
    }

    #[test]
    fn pretty_print_ast_as_indented_tree() {
        let span = Span::default();
        let unit = CompUnit {
            items: vec![CompUnitItem::FuncDef(FuncDef {
                decl: FuncDecl {
                    return_type: BType {
                        kind: BTypeKind::Int,
                        span,
                    },
                    name: "main".into(),
                    params: Vec::new(),
                    span,
                },
                body: Block {
                    items: vec![BlockItem::Stmt(Stmt {
                        kind: StmtKind::Return(Some(Expr {
                            kind: ExprKind::IntLiteral("0".into()),
                            span,
                        })),
                        span,
                    })],
                    span,
                },
            })],
            span,
        };

        assert_eq!(
            unit.to_string(),
            "CompUnit\n  FuncDef name=main return=int\n    Params\n    Body\n      Block\n        Return\n          IntLiteral value=0\n"
        );
    }
}

mod lexer_tests {
    use super::super::lexer::{LexError, LexErrorKind, Lexer};
    use super::super::token::{SourcePos, Span, Token, TokenKind};

    #[test]
    fn lex_basic_program() {
        let tokens = Lexer::tokenize("const bool flag = true && false; int *p = &value;").unwrap();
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
                TokenKind::KwInt,
                TokenKind::Star,
                TokenKind::Identifier("p".into()),
                TokenKind::Assign,
                TokenKind::Ampersand,
                TokenKind::Identifier("value".into()),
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
                span: Span {
                    start: SourcePos {
                        byte: 3,
                        line: 2,
                        column: 3,
                    },
                    end: SourcePos {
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
    fn reject_lone_logical_or_character() {
        let error = Lexer::tokenize("a | b").unwrap_err();
        assert_eq!(error.kind, LexErrorKind::UnexpectedCharacter('|'));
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

mod parser_tests {
    use super::super::ast::{
        BTypeKind, BinaryOp, BlockItem, CompUnitItem, Decl, DeclaratorOp, Expr, ExprKind, InitVal,
        Stmt, StmtKind, UnaryOp,
    };
    use super::super::parser::{ParseErrorKind, test_support};
    use super::super::token::TokenKind;

    #[test]
    fn parser_trait_gives_unified_interface() {
        let expr = test_support::parse_complete_expression("1 + 2").unwrap();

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
        let expr = test_support::parse_complete_expression("1 + 2 * 3").unwrap();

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
        let expr = test_support::parse_complete_expression("-foo(1, 2)[3]").unwrap();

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
    fn parse_pointer_dereference_as_unary_operator() {
        let expr = test_support::parse_complete_expression("*values[0]").unwrap();

        match expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Deref,
                operand,
            } => {
                assert!(matches!(operand.kind, ExprKind::Index { .. }));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn parse_address_of_as_unary_operator() {
        let expr = test_support::parse_complete_expression("&values[0]").unwrap();

        match expr.kind {
            ExprKind::Unary {
                op: UnaryOp::AddressOf,
                operand,
            } => {
                assert!(matches!(operand.kind, ExprKind::Index { .. }));
            }
            other => panic!("unexpected expression: {other:?}"),
        }
    }

    #[test]
    fn preserve_grouped_expression_span() {
        let expr = test_support::parse_complete_expression("(1 + 2) * 3").unwrap();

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
        let error = test_support::parse_complete_expression("flag true").unwrap_err();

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
        let error = test_support::parse_complete_expression("foo(1, 2").unwrap_err();

        assert_eq!(
            error.kind,
            ParseErrorKind::UnexpectedEnd {
                expected: "`,` or `)`"
            }
        );
    }

    #[test]
    fn report_farthest_error_for_incomplete_top_level_item() {
        let error = test_support::parse_comp_unit_from_source("int main(").unwrap_err();

        assert_eq!(
            error.kind,
            ParseErrorKind::UnexpectedEnd { expected: "`)`" }
        );
    }

    #[test]
    fn report_farthest_error_for_invalid_block_item() {
        let error = test_support::parse_block("{ int x = ; }").unwrap_err();

        assert_eq!(
            error.kind,
            ParseErrorKind::UnexpectedToken {
                expected: "expression",
                found: TokenKind::Semicolon,
            }
        );
    }

    #[test]
    fn parser_can_stop_after_one_expression() {
        let expr = test_support::parse_complete_expression("foo(1) + bar[0] || baz").unwrap();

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
        let expr = test_support::parse_complete_expression("a = b = c").unwrap();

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
        let expr = test_support::parse_complete_expression("a = 1, b = 2").unwrap();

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
        let unit = test_support::parse_comp_unit_from_source("int a = 1, b = 2;").unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Var(decl)) => {
                assert_eq!(decl.defs.len(), 2);
                assert!(matches!(
                    decl.defs[0].init.as_ref(),
                    Some(InitVal::Expr(Expr { kind: ExprKind::IntLiteral(value), .. })) if value == "1"
                ));
                assert!(matches!(
                    decl.defs[1].init.as_ref(),
                    Some(InitVal::Expr(Expr { kind: ExprKind::IntLiteral(value), .. })) if value == "2"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_array_var_definitions_with_dimensions() {
        let unit = test_support::parse_comp_unit_from_source(
            "int values[10], matrix[rows + 1][2] = seed;",
        )
        .unwrap();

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
                    decl.defs[1].init.as_ref(),
                    Some(InitVal::Expr(Expr { kind: ExprKind::Identifier(name), .. })) if name == "seed"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_pointer_and_array_declarator_precedence() {
        let unit =
            test_support::parse_comp_unit_from_source("int *values[10], (*matrix)[2];").unwrap();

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
        let unit = test_support::parse_comp_unit_from_source("const int mask[8] = value;").unwrap();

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
                    &decl.defs[0].init,
                    InitVal::Expr(Expr { kind: ExprKind::Identifier(name), .. }) if name == "value"
                ));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_braced_array_initializers() {
        let unit = test_support::parse_comp_unit_from_source("int a[] = {1, 2, {3, 4},};").unwrap();

        match &unit.items[0] {
            CompUnitItem::Decl(Decl::Var(decl)) => {
                assert_eq!(decl.defs.len(), 1);
                let Some(InitVal::List { items, .. }) = decl.defs[0].init.as_ref() else {
                    panic!("expected braced initializer");
                };
                assert_eq!(items.len(), 3);
                assert!(matches!(
                    &items[0],
                    InitVal::Expr(Expr { kind: ExprKind::IntLiteral(value), .. }) if value == "1"
                ));
                assert!(matches!(&items[2], InitVal::List { items, .. } if items.len() == 2));
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_function_params_with_unsized_outer_array_dimensions() {
        let unit = test_support::parse_comp_unit_from_source(
            "int sum(int values[], int matrix[][2]) { return values[0]; }",
        )
        .unwrap();

        match &unit.items[0] {
            CompUnitItem::FuncDef(func) => {
                assert_eq!(func.decl.params.len(), 2);
                assert_eq!(func.decl.params[0].declarator.ident.name, "values");
                assert!(matches!(
                    func.decl.params[0].declarator.ops.as_slice(),
                    [DeclaratorOp::Array { length: None, .. }]
                ));
                assert_eq!(func.decl.params[1].declarator.ident.name, "matrix");
                assert!(matches!(
                    func.decl.params[1].declarator.ops.as_slice(),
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
        let decl = test_support::parse_var_decl("int values[];").unwrap();

        assert_eq!(decl.defs[0].declarator.ident.name, "values");
        assert!(matches!(
            decl.defs[0].declarator.ops.as_slice(),
            [DeclaratorOp::Array { length: None, .. }]
        ));
    }

    #[test]
    fn parse_unsized_non_outer_param_dimensions() {
        let param = test_support::parse_func_param("int matrix[2][]").unwrap();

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
        let expr = test_support::parse_complete_expression("foo(a = 1, b = 2)").unwrap();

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
        let unit = test_support::parse_comp_unit_from_source(
            "const int limit = 3; int counter = 0; int add(int lhs, int rhs) { return lhs + rhs; }",
        )
        .unwrap();
        let items = &unit.items;

        assert_eq!(items.len(), 3);
        assert!(matches!(items[0], CompUnitItem::Decl(Decl::Const(_))));
        assert!(matches!(items[1], CompUnitItem::Decl(Decl::Var(_))));
        match &items[2] {
            CompUnitItem::FuncDef(func) => {
                assert_eq!(func.decl.return_type.kind, BTypeKind::Int);
                assert_eq!(func.decl.name, "add");
                assert_eq!(func.decl.params.len(), 2);
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_function_declarations() {
        let unit =
            test_support::parse_comp_unit_from_source("int add(int lhs, int rhs); void log();")
                .unwrap();
        let items = &unit.items;

        assert_eq!(items.len(), 2);
        match &items[0] {
            CompUnitItem::FuncDecl(func) => {
                assert_eq!(func.return_type.kind, BTypeKind::Int);
                assert_eq!(func.name, "add");
                assert_eq!(func.params.len(), 2);
            }
            other => panic!("unexpected item: {other:?}"),
        }
        match &items[1] {
            CompUnitItem::FuncDecl(func) => {
                assert_eq!(func.return_type.kind, BTypeKind::Void);
                assert_eq!(func.name, "log");
                assert!(func.params.is_empty());
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn parse_if_else_and_return_statements() {
        let stmt = test_support::parse_stmt("if (flag) return 1; else return 0;").unwrap();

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
        let stmt = test_support::parse_stmt("arr[i] = foo(1);").unwrap();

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
        let stmt = test_support::parse_stmt("arr[i] + 1;").unwrap();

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
        let block = test_support::parse_block("{ int x = 1; x = x + 1; return x; }").unwrap();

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
