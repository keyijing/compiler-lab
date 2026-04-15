use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{generate_koopa_text_from_comp_unit, generate_program_from_comp_unit};

fn lower(source: &str) -> String {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    generate_koopa_text_from_comp_unit(&unit).unwrap()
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
    let program = generate_program_from_comp_unit(&unit).unwrap();
    let text = crate::ir::generate_koopa_text(&program).unwrap();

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
