use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{generate_koopa_text, generate_program_with_analysis};
use crate::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

fn lower(source: &str) -> String {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    generate_koopa_text(&program).unwrap()
}

#[test]
fn lower_simple_function_to_koopa() {
    let ir = lower("int main() { int x = 1; return x + 2; }");

    assert!(ir.contains("fun @main(): i32"));
    assert!(ir.contains("%entry:"));
    assert!(ir.contains("alloc i32"));
    assert!(ir.contains("add"));
    assert!(ir.contains("ret"));
}

#[test]
fn lower_short_circuit_and_loops() {
    let ir = lower("int main() { int x = 0; while (x < 3 && x != 1) { x = x + 1; } return x; }");

    assert!(ir.contains("while.cond"));
    assert!(ir.contains("br"));
    assert!(ir.contains("land.rhs"));
    assert!(ir.contains("jump"));
}

#[test]
fn lower_global_and_array_access() {
    let tokens = Lexer::tokenize(
        "const int g = 1; int main() { int values[3]; values[1] = g; return values[1]; }",
    )
    .unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    let text = generate_koopa_text(&program).unwrap();

    assert!(text.contains("global @g = alloc i32, 1"));
    assert!(text.contains("getelemptr"));
    assert!(text.contains("load @g"));
}

#[test]
fn lower_pointer_dereference() {
    let ir = lower("int first(int values[]) { *values = 2; return *values; }");

    assert!(ir.contains("alloc *i32"));
    assert!(ir.contains("store 2"));
    assert!(ir.contains("load"));
}

#[test]
fn lower_indexing_with_typed_pointer_ops() {
    let ir = lower("int pick(int values[], int matrix[][2]) { return values[1] + matrix[1][1]; }");

    assert!(ir.contains("getptr"));
    assert!(ir.contains("getelemptr"));
}

#[test]
fn lower_assignment_and_comma_lvalues() {
    let ir = lower(
        "int main() { int lhs = 0; int rhs = 3; (lhs = rhs) = 1; (0, lhs) = 2; return lhs; }",
    );

    assert!(ir.matches("store").count() >= 5);
    assert!(ir.contains("store 1"));
    assert!(ir.contains("store 2"));
}

#[test]
fn lower_discarded_function_identifier() {
    let ir = lower("int f() { return 1; } int main() { f; return 0; }");

    assert!(ir.contains("fun @f(): i32"));
    assert!(ir.contains("fun @main(): i32"));
}

#[test]
fn lower_alloc_names_with_unique_suffixes() {
    let ir = lower("int main(int x) { int x = 1; { int x = 2; return x; } }");

    assert!(ir.contains("%x.0 = alloc i32"));
    assert!(ir.contains("%x.1 = alloc i32"));
    assert!(ir.contains("%x.2 = alloc i32"));
}
