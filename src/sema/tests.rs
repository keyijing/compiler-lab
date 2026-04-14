use crate::frontend::ast::BTypeKind;
use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::sema::{
    Analyzer, ArrayLength, AstVisitor, FunctionType, NodeKind, ScopeKind, SemanticError,
    SemanticErrorKind, StorageClass, SymbolKind, SymbolTable, Type, analyze_comp_unit,
    normalize_comp_unit,
};

fn analyze(source: &str) -> SymbolTable {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    analyze_comp_unit(&unit).unwrap()
}

fn analyze_err(source: &str) -> SemanticError {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    analyze_comp_unit(&unit).unwrap_err()
}

#[test]
fn build_scopes_symbols_and_visit_results() {
    let source = r#"
        const int g = 1;
        const int h = g;
        int add(int lhs, int rhs) { return lhs + rhs; }
    "#;
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let symbols = analyze_comp_unit(&unit).unwrap();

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

    let ast = normalize_comp_unit(&unit);
    let ast_items = ast.iter().collect::<Vec<_>>();
    let NodeKind::Decl(decl) = &ast_items[1].kind else {
        panic!("expected normalized declaration");
    };
    let NodeKind::Identifier(_) = &decl.init.kind else {
        panic!("expected identifier initializer");
    };

    let mut analyzer = Analyzer::new();
    analyzer.visit(&ast).unwrap();
    let value = analyzer
        .visit(decl.init.as_ref())
        .unwrap()
        .expect("identifier initializer must have a value");

    assert_eq!(value.ty, Type::int().with_const(true));
    assert!(value.is_lvalue);
}

#[test]
fn expose_normalized_semantic_ast() {
    let tokens = Lexer::tokenize("const int g = 1; int main() { int x = g; return x; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let _symbols = analyze_comp_unit(&unit).unwrap();
    let ast = normalize_comp_unit(&unit);
    let items = ast.iter().collect::<Vec<_>>();

    assert_eq!(items.len(), 2);
    assert!(matches!(
        items[0].kind,
        NodeKind::Decl(ref decl)
            if decl.var.name == "g"
                && matches!(decl.var.ty, Type::BType { is_const: true, .. })
    ));
    assert!(matches!(items[1].kind, NodeKind::FuncDef(_)));

    let NodeKind::FuncDef(func) = &items[1].kind else {
        panic!("expected normalized function declaration");
    };
    let NodeKind::Block { item: body } = &func.body.kind else {
        panic!("expected normalized block body");
    };
    let body_items = crate::sema::seq_iter(body).collect::<Vec<_>>();

    assert!(matches!(
        body_items[0].kind,
        NodeKind::Decl(ref decl)
            if decl.var.name == "x"
                && matches!(decl.var.ty, Type::BType { is_const: false, .. })
    ));
    assert!(matches!(body_items[1].kind, NodeKind::Return(_)));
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
fn reject_const_symbols_in_array_lengths() {
    let error = analyze_err("const int n = 2; int values[n];");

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
fn normalize_unsized_array_params_into_omitted_array_lengths() {
    let tokens = Lexer::tokenize("int first(int values[]) { return values[0]; }").unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let items = ast.iter().collect::<Vec<_>>();

    let NodeKind::FuncDef(func) = &items[0].kind else {
        panic!("expected normalized function");
    };

    assert_eq!(
        func.params[0].ty,
        Type::Array {
            element: Box::new(Type::int()),
            length: ArrayLength::Omitted,
        }
    );
}
