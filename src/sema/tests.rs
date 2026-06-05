use crate::frontend::ast::{BTypeKind, BinaryOp, UnaryOp};
use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::sema::{
    ArrayLength, BlockItem, CompUnitItem, ExprKind, FunctionType, InitItem, ScopeKind,
    SemanticError, SemanticErrorKind, StmtKind, StorageClass, SymbolKind, SymbolTable, Type,
    analyze_comp_unit,
};

fn analyze(source: &str) -> SymbolTable {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    analyze_comp_unit(&unit).unwrap().1.symbols
}

fn analyze_err(source: &str) -> SemanticError {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    analyze_comp_unit(&unit).unwrap_err()
}

#[test]
fn build_scopes_symbols_and_analyze_results() {
    let source = r#"
        const int g = 1;
        const int h = g;
        int add(int lhs, int rhs) { return lhs + rhs; }
    "#;
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();
    let symbols = analysis.symbols.clone();

    let global = &symbols.scopes[0];
    assert_eq!(global.kind, ScopeKind::Global);
    assert!(global.symbols.contains_key("g"));
    assert!(global.symbols.contains_key("h"));
    assert!(global.symbols.contains_key("add"));

    let add_symbol_id = global.symbols["add"];
    let add_symbol = &symbols.symbols[add_symbol_id];
    assert_eq!(add_symbol.kind, SymbolKind::Function);
    assert_eq!(
        add_symbol.ty,
        Type::Function(FunctionType {
            return_type: Box::new(Type::int()),
            params: vec![Type::int(), Type::int()],
        })
    );

    let function_scope = symbols
        .scopes
        .iter()
        .find(|scope| {
            scope.kind
                == ScopeKind::Function {
                    function: add_symbol_id,
                }
        })
        .unwrap();
    assert!(function_scope.symbols.contains_key("lhs"));
    assert!(function_scope.symbols.contains_key("rhs"));

    let CompUnitItem::Decl(decl) = &ast.items[1] else {
        panic!("expected normalized declaration");
    };
    let init = decl.init.as_ref().expect("expected identifier initializer");
    let init_attr = analysis.init_attributes(init).unwrap();
    assert_eq!(init_attr.ty, Type::int().with_const(true));
    assert!(!init_attr.is_lvalue);
    assert_eq!(init_attr.value, Some(1));
    assert!(matches!(
        init.items.as_slice(),
        [InitItem::Expr(expr)] if matches!(expr.kind, ExprKind::Identifier(_))
    ));

    let [InitItem::Expr(init)] = init.items.as_slice() else {
        panic!("expected expression initializer");
    };
    let value = analysis.expr_attributes(init).unwrap();

    assert_eq!(value.ty, Type::int().with_const(true));
    assert!(value.is_lvalue);
}

#[test]
fn expose_normalized_semantic_ast() {
    let tokens = Lexer::tokenize("const int g = 1; int main() { int x = g; return x; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    assert_eq!(ast.items.len(), 2);
    assert!(matches!(
        ast.items[0],
        CompUnitItem::Decl(ref decl)
            if decl.var.name == "g"
                && matches!(decl.var.ty, Type::BType { is_const: true, .. })
    ));
    assert!(matches!(ast.items[1], CompUnitItem::FuncDef(_)));

    let CompUnitItem::FuncDef(func) = &ast.items[1] else {
        panic!("expected normalized function declaration");
    };

    assert!(matches!(
        func.body.items[0],
        BlockItem::Decl(ref decl)
            if decl.var.name == "x"
                && matches!(decl.var.ty, Type::BType { is_const: false, .. })
    ));
    assert!(matches!(
        func.body.items[1],
        BlockItem::Stmt(ref stmt)
            if matches!(stmt.kind, StmtKind::Return | StmtKind::ReturnValue(_))
    ));
}

#[test]
fn assign_stable_distinct_node_ids_during_analysis() {
    let tokens =
        Lexer::tokenize("int sum(int values[]) { int local = values[0]; return local; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Decl(local_decl) = &func.body.items[0] else {
        panic!("expected local declaration");
    };
    let init = local_decl.init.as_ref().expect("expected initializer");
    let BlockItem::Stmt(ret_stmt) = &func.body.items[1] else {
        panic!("expected return statement");
    };

    assert_ne!(ast.id, func.decl.id);
    assert_ne!(func.decl.id, func.decl.params[0].id);
    assert_ne!(func.decl.id, func.body.id);
    assert_ne!(local_decl.id, local_decl.var.id);
    assert_ne!(local_decl.id, init.id);
    let [InitItem::Expr(init)] = init.items.as_slice() else {
        panic!("expected expression initializer");
    };
    assert_ne!(local_decl.id, init.id);
    assert_ne!(ret_stmt.id, init.id);
}

#[test]
fn store_constant_expression_values_in_analysis() {
    let tokens = Lexer::tokenize("const int g = 1; int h = g + 2; int values[1 + 2 * 3];").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::Decl(global_init) = &ast.items[1] else {
        panic!("expected global initializer declaration");
    };
    let init = global_init.init.as_ref().unwrap();
    let init_val_attr = analysis.init_attributes(init).unwrap();
    assert_eq!(init_val_attr.ty, Type::int());
    assert_eq!(init_val_attr.value, Some(3));
    let [InitItem::Expr(init)] = init.items.as_slice() else {
        panic!("expected expression initializer");
    };
    let init_attr = analysis.expr_attributes(init).unwrap();
    assert_eq!(init_attr.value, Some(3));

    let CompUnitItem::Decl(array_decl) = &ast.items[2] else {
        panic!("expected array declaration");
    };
    assert_eq!(
        array_decl.var.ty,
        Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Const(7),
        }
    );
}

#[test]
fn expose_resolved_decl_param_and_function_types_in_analysis() {
    let tokens =
        Lexer::tokenize("int sum(int values[], int n) { int local[1 + 2]; return values[n]; }")
            .unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    assert_eq!(
        analysis.resolved_function_type(&func.decl),
        Some(&FunctionType {
            return_type: Box::new(Type::int()),
            params: vec![Type::Pointer(Box::new(Type::int())), Type::int()],
        })
    );
    assert_eq!(
        analysis.resolved_var_type(&func.decl.params[0]),
        Some(&Type::Pointer(Box::new(Type::int())))
    );
    assert_eq!(
        analysis.resolved_var_type(&func.decl.params[1]),
        Some(&Type::int())
    );

    let BlockItem::Decl(local_decl) = &func.body.items[0] else {
        panic!("expected local declaration");
    };
    assert_eq!(
        analysis.resolved_decl_type(local_decl),
        Some(&Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Const(3),
        })
    );
    assert_eq!(
        analysis.resolved_var_type(&local_decl.var),
        Some(&Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Const(3),
        })
    );
}

#[test]
fn analyze_decl_groups_into_individual_decls() {
    let tokens = Lexer::tokenize("const int a = 1; int b = 2, c;").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    assert_eq!(ast.items.len(), 3);
    assert!(matches!(
        ast.items[0],
        CompUnitItem::Decl(ref decl)
            if decl.var.name == "a"
                && matches!(decl.var.ty, crate::sema::Type::BType { is_const: true, .. })
    ));
    assert!(matches!(
        ast.items[1],
        CompUnitItem::Decl(ref decl)
            if decl.var.name == "b"
                && matches!(decl.var.ty, crate::sema::Type::BType { is_const: false, .. })
    ));
    assert!(
        matches!(ast.items[2], CompUnitItem::Decl(ref decl) if decl.var.name == "c" && decl.init.is_none())
    );
}

#[test]
fn analyze_array_declarators_into_nested_types() {
    let tokens =
        Lexer::tokenize("const int seed = 1; const int matrix[1 + 2][4] = {seed};").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::Decl(decl) = &ast.items[1] else {
        panic!("expected normalized declaration");
    };
    assert_eq!(decl.var.name, "matrix");
    let crate::sema::Type::Array { length, element } = &decl.var.ty else {
        panic!("expected outer array type");
    };
    assert_eq!(length, &crate::sema::ArrayLength::Const(3));
    let crate::sema::Type::Array { length, .. } = element.as_ref() else {
        panic!("expected inner array type");
    };
    assert_eq!(length, &crate::sema::ArrayLength::Const(4));
}

#[test]
fn analyze_integer_literals_to_values() {
    let tokens = Lexer::tokenize("int main() { return 0x133fAb + 01234; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Stmt(stmt) = &func.body.items[0] else {
        panic!("expected normalized statement");
    };
    let StmtKind::ReturnValue(expr) = &stmt.kind else {
        panic!("expected normalized return");
    };
    let ExprKind::Binary(binary) = &expr.kind else {
        panic!("expected binary expression");
    };

    assert!(matches!(binary.lhs.kind, ExprKind::IntLiteral(ref value) if value == "0x133fAb"));
    assert!(matches!(binary.rhs.kind, ExprKind::IntLiteral(ref value) if value == "01234"));
    assert_eq!(
        analysis
            .expr_attributes(&binary.lhs)
            .and_then(|attributes| attributes.value),
        Some(1_261_483)
    );
    assert_eq!(
        analysis
            .expr_attributes(&binary.rhs)
            .and_then(|attributes| attributes.value),
        Some(668)
    );
}

#[test]
fn assignment_and_comma_expressions_store_constant_values() {
    let tokens = Lexer::tokenize("int main() { int x = 0; return x = 1; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Stmt(stmt) = &func.body.items[1] else {
        panic!("expected normalized statement");
    };
    let StmtKind::ReturnValue(expr) = &stmt.kind else {
        panic!("expected normalized return");
    };

    assert_eq!(
        analysis
            .expr_attributes(expr)
            .and_then(|attributes| attributes.value),
        Some(1)
    );

    let tokens = Lexer::tokenize("int main() { return (1, 2); }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Stmt(stmt) = &func.body.items[0] else {
        panic!("expected normalized statement");
    };
    let StmtKind::ReturnValue(expr) = &stmt.kind else {
        panic!("expected normalized return");
    };

    assert_eq!(
        analysis
            .expr_attributes(expr)
            .and_then(|attributes| attributes.value),
        Some(2)
    );
}

#[test]
fn reject_integer_literals_outside_i64_range() {
    let error = analyze_err("int main() { return 0x8000000000000000; }");

    assert_eq!(error.kind, SemanticErrorKind::InvalidIntegerLiteral);
}

#[test]
fn analyze_operators_into_dedicated_nodes() {
    let tokens = Lexer::tokenize("int main() { return 1 + 2; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Stmt(stmt) = &func.body.items[0] else {
        panic!("expected normalized statement");
    };
    let StmtKind::ReturnValue(expr) = &stmt.kind else {
        panic!("expected normalized return");
    };
    let ExprKind::Binary(binary) = &expr.kind else {
        panic!("expected binary expr");
    };

    assert_eq!(binary.op, BinaryOp::Add);
    assert!(matches!(binary.lhs.kind, ExprKind::IntLiteral(_)));
    assert!(matches!(binary.rhs.kind, ExprKind::IntLiteral(_)));
}

#[test]
fn display_normalized_ast_pretty_prints_structure() {
    let tokens =
        Lexer::tokenize("const int low = 1, high = 4; int main() { return low + high; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();
    let printed = ast.to_string();

    assert!(printed.contains("CompUnit"));
    assert!(printed.contains("Decl name=low type=const int"));
    assert!(printed.contains("Decl name=high type=const int"));
    assert!(printed.contains("FuncDef name=main return=int"));
    assert!(printed.contains("Return"));
    assert!(printed.contains("BinaryExpr op=`+`"));
}

#[test]
fn reject_duplicate_symbols_in_same_scope() {
    let error = analyze_err("int main(int value, int value) { return value; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::DuplicateSymbol { ref name, .. } if name == "value"
    ));
}

#[test]
fn allow_shadowing_in_nested_blocks() {
    let symbols = analyze(
        "int main() { int value = 1; { bool value = false; return value; } return value; }",
    );

    assert_eq!(
        symbols
            .symbols
            .iter()
            .filter(|symbol| symbol.name == "value")
            .count(),
        2
    );
    assert!(symbols.symbols.iter().any(|symbol| {
        symbol.name == "value"
            && symbol.ty == Type::bool()
            && symbol.storage_class == StorageClass::Local
    }));
}

#[test]
fn reject_undefined_symbol_use() {
    let error = analyze_err("int main() { return missing; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::UndefinedSymbol { ref name } if name == "missing"
    ));
}

#[test]
fn reject_forward_reference_to_later_global_function() {
    let error =
        analyze_err("int main() { return add(1, 2); } int add(int x, int y) { return x + y; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::UndefinedSymbol { ref name } if name == "add"
    ));
}

#[test]
fn allow_declared_function_before_later_definition() {
    analyze(
        "int add(int x, int y); int main() { return add(1, 2); } int add(int x, int y) { return x + y; }",
    );
}

#[test]
fn allow_function_declaration_without_definition() {
    analyze("int ext(int x); int main() { return ext(1); }");
}

#[test]
fn reject_function_definition_with_conflicting_declaration() {
    let error = analyze_err("int f(int x); int f(bool x) { return x; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::DuplicateSymbol { ref name, .. } if name == "f"
    ));
}

#[test]
fn reject_duplicate_function_definitions() {
    let error = analyze_err("int f() { return 1; } int f() { return 2; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::DuplicateSymbol { ref name, .. } if name == "f"
    ));
}

#[test]
fn allow_self_recursive_calls() {
    analyze("int fact(int n) { if (n) return fact(n - 1); return 1; }");
}

#[test]
fn reject_invalid_control_flow_outside_loop() {
    let break_error = analyze_err("int main() { break; }");
    assert_eq!(break_error.kind, SemanticErrorKind::BreakOutsideLoop);

    let continue_error = analyze_err("int main() { continue; }");
    assert_eq!(continue_error.kind, SemanticErrorKind::ContinueOutsideLoop);
}

#[test]
fn reject_assignment_to_const_and_non_lvalue() {
    let const_error = analyze_err("int main() { const int value = 1; value = 2; return 0; }");
    assert!(matches!(
        const_error.kind,
        SemanticErrorKind::AssignToImmutable { ref name } if name == "value"
    ));

    let lvalue_error = analyze_err("int main() { (1 + 2) = 3; return 0; }");
    assert_eq!(
        lvalue_error.kind,
        SemanticErrorKind::InvalidAssignmentTarget
    );
}

#[test]
fn allow_assignment_and_comma_to_preserve_lvalue_shape() {
    analyze("int main() { int lhs = 0; int rhs = 0; (lhs = rhs) = 1; (0, lhs) = 2; return lhs; }");
}

#[test]
fn reject_call_shape_mismatches() {
    let not_callable = analyze_err("int main() { int value = 1; return value(); }");
    assert!(matches!(
        not_callable.kind,
        SemanticErrorKind::NotCallable {
            found: Type::BType {
                kind: BTypeKind::Int,
                is_const: false,
            }
        }
    ));

    let wrong_arity = analyze_err("int add(int x) { return x; } int main() { return add(); }");
    assert_eq!(
        wrong_arity.kind,
        SemanticErrorKind::ArgumentCountMismatch {
            expected: 1,
            found: 0
        }
    );
}

#[test]
fn reject_return_type_mismatches() {
    let wrong_type = analyze_err("int main() { return; }");
    assert!(matches!(
        wrong_type.kind,
        SemanticErrorKind::MissingReturnValue {
            expected: Type::BType {
                kind: BTypeKind::Int,
                is_const: false,
            }
        }
    ));

    let unexpected_value = analyze_err("void noop() { return 1; }");
    assert_eq!(
        unexpected_value.kind,
        SemanticErrorKind::UnexpectedReturnValue
    );
}

#[test]
fn reject_non_constant_array_lengths() {
    let error = analyze_err("int main() { int n = 2; int arr[n]; return 0; }");

    assert!(matches!(
        error.kind,
        SemanticErrorKind::NonConstantExpression {
            context: "array length"
        }
    ));
}

#[test]
fn allow_pure_constant_array_lengths() {
    let symbols = analyze("int values[1 + 2 * 3];");
    let values = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "values")
        .unwrap();

    assert!(matches!(
        values.ty,
        Type::Array {
            length: ArrayLength::Const(7),
            ..
        }
    ));
}

#[test]
fn allow_const_symbols_in_array_lengths() {
    let symbols = analyze("const int n = 2; int values[n];");
    let values = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "values")
        .unwrap();

    assert!(matches!(
        values.ty,
        Type::Array {
            length: ArrayLength::Const(2),
            ..
        }
    ));
}

#[test]
fn analyze_array_initializers_with_c_brace_rules() {
    let unit =
        parse_comp_unit(Lexer::tokenize("int matrix[2][2] = {{1}, 2, 3};").unwrap()).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let matrix = analysis
        .symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "matrix")
        .unwrap();
    assert_eq!(
        matrix.ty,
        Type::Array {
            element: Box::new(Type::Array {
                element: Box::new(Type::int()),
                length: ArrayLength::Const(2),
            }),
            length: ArrayLength::Const(2),
        }
    );

    let CompUnitItem::Decl(matrix_decl) = &ast.items[0] else {
        panic!("expected matrix declaration");
    };
    let completed = matrix_decl
        .init
        .as_ref()
        .expect("expected completed initializer");
    let completed_attr = analysis.init_attributes(completed).unwrap();
    assert_eq!(completed_attr.ty, matrix.ty);
    assert!(!completed_attr.is_lvalue);
    assert_eq!(completed_attr.value, None);
    assert!(matches!(
        completed.items.as_slice(),
        [
            InitItem::Expr(_),
            InitItem::Zero(4),
            InitItem::Expr(_),
            InitItem::Expr(_),
        ]
    ));
}

#[test]
fn reject_excess_array_initializer_elements() {
    let error = analyze_err("int values[2] = {1, 2, 3};");

    assert_eq!(error.kind, SemanticErrorKind::ExcessInitializerElements);
}

#[test]
fn reject_braced_scalar_initializers() {
    let error = analyze_err("int value = {1};");

    assert_eq!(error.kind, SemanticErrorKind::InvalidScalarInitializer);
}

#[test]
fn reject_negative_array_lengths() {
    let error = analyze_err("int values[-1];");

    assert_eq!(error.kind, SemanticErrorKind::InvalidArrayLength);
}

#[test]
fn reject_unsized_non_outer_param_dimensions() {
    let error = analyze_err("int sum(int matrix[2][]) { return 0; }");

    assert_eq!(error.kind, SemanticErrorKind::InvalidArrayLengthOmission);
}

#[test]
fn reject_unsized_arrays_outside_params() {
    let error = analyze_err("int values[];");

    assert_eq!(error.kind, SemanticErrorKind::UnsizedArrayOutsideParam);
}

#[test]
fn reject_unsized_array_definitions_even_with_initializers() {
    let error = analyze_err("int values[] = {1, 2, 3};");

    assert_eq!(error.kind, SemanticErrorKind::UnsizedArrayOutsideParam);
}

#[test]
fn preserve_pointer_array_declarator_shape() {
    let symbols = analyze("int *values[3]; int (*matrix)[2];");
    let values = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "values")
        .unwrap();
    let matrix = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "matrix")
        .unwrap();

    assert_eq!(
        values.ty,
        Type::Array {
            element: Box::new(Type::Pointer(Box::new(Type::int()))),
            length: ArrayLength::Const(3),
        }
    );
    assert_eq!(
        matrix.ty,
        Type::Pointer(Box::new(Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Const(2),
        }))
    );
}

#[test]
fn allow_dereferencing_pointer_params() {
    analyze("int first(int values[]) { return *values; }");
    analyze("int set(int values[]) { *values = 2; return values[0]; }");
}

#[test]
fn allow_taking_addresses_of_lvalues() {
    let tokens =
        Lexer::tokenize("int main() { int value = 1; int *ptr = &value; return *ptr; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };
    let BlockItem::Decl(ptr_decl) = &func.body.items[1] else {
        panic!("expected pointer declaration");
    };
    let init = ptr_decl
        .init
        .as_ref()
        .expect("expected pointer initializer");
    let [InitItem::Expr(expr)] = init.items.as_slice() else {
        panic!("expected expression initializer");
    };
    let attr = analysis.expr_attributes(expr).unwrap();

    assert_eq!(attr.ty, Type::Pointer(Box::new(Type::int())));
    assert!(!attr.is_lvalue);
    assert_eq!(attr.value, None);
}

#[test]
fn reject_taking_addresses_of_non_lvalues() {
    let error = analyze_err("int main() { int *ptr = &(1 + 2); return 0; }");

    assert_eq!(
        error.kind,
        SemanticErrorKind::InvalidUnaryOperand {
            op: UnaryOp::AddressOf,
            found: Type::int(),
        }
    );
}

#[test]
fn reject_dereferencing_non_pointer_values() {
    let error = analyze_err("int main() { int value; return *value; }");

    assert_eq!(
        error.kind,
        SemanticErrorKind::InvalidUnaryOperand {
            op: UnaryOp::Deref,
            found: Type::int(),
        }
    );
}

#[test]
fn decay_array_params_to_pointer_types() {
    let symbols = analyze(
        "int first(int values[]) { return values[0]; } int main() { int values[3]; return first(values); }",
    );
    let first = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "first")
        .unwrap();

    assert_eq!(
        first.ty,
        Type::Function(FunctionType {
            return_type: Box::new(Type::int()),
            params: vec![Type::Pointer(Box::new(Type::int()))],
        })
    );
}

#[test]
fn allow_passing_multidimensional_arrays_to_unsized_outer_params() {
    let symbols = analyze(
        "int pick(int matrix[][2]) { return matrix[0][1]; } int main() { int matrix[3][2]; return pick(matrix); }",
    );
    let pick = symbols
        .symbols
        .iter()
        .find(|symbol| symbol.name == "pick")
        .unwrap();

    assert_eq!(
        pick.ty,
        Type::Function(FunctionType {
            return_type: Box::new(Type::int()),
            params: vec![Type::Pointer(Box::new(Type::Array {
                element: Box::new(Type::int()),
                length: ArrayLength::Const(2),
            }))],
        })
    );
}

#[test]
fn analyze_unsized_array_params_into_pointer_types() {
    let tokens = Lexer::tokenize("int first(int values[]) { return values[0]; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, _analysis) = analyze_comp_unit(&unit).unwrap();

    let CompUnitItem::FuncDef(func) = &ast.items[0] else {
        panic!("expected normalized function");
    };

    assert_eq!(func.decl.params[0].ty, Type::Pointer(Box::new(Type::int())));
}

#[test]
fn compute_type_sizes_in_bytes() {
    assert_eq!(Type::int().size(), Some(4));
    assert_eq!(Type::bool().size(), Some(4));
    assert_eq!(Type::void().size(), Some(0));
    assert_eq!(
        Type::Array {
            element: Box::new(Type::Array {
                element: Box::new(Type::int()),
                length: ArrayLength::Const(2),
            }),
            length: ArrayLength::Const(3),
        }
        .size(),
        Some(24)
    );
    assert_eq!(
        Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Omitted,
        }
        .size(),
        None
    );
}
