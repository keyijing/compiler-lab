use std::collections::HashSet;

use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{Program, generate_ir_text, generate_program_with_analysis};
use crate::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

fn lower_program(source: &str) -> Program {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    generate_program_with_analysis(&ast, analysis).unwrap()
}

fn lower(source: &str) -> String {
    let program = lower_program(source);
    generate_ir_text(&program).unwrap()
}

#[test]
fn lower_simple_function_to_ir() {
    let ir = lower("int main() { int x = 1; return x + 2; }");

    assert!(ir.contains("fun @main("));
    assert!(ir.contains(".Lmain_entry:"));
    assert!(ir.contains("source x.0: 4 bytes"));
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
fn lower_short_circuit_assignment_uses_target_place() {
    let ir = lower("int main() { int x = 1; int y = x && 1; return y; }");

    assert!(ir.contains("logic.true"));
    assert!(ir.contains("logic.false"));
    assert!(ir.contains("store 1, y.1"));
    assert!(ir.contains("store 0, y.1"));
    assert!(!ir.contains("phi"));
    assert!(!ir.contains("logic.result"));
}

#[test]
fn lower_short_circuit_value_without_target_uses_phi() {
    let ir = lower("int main() { int x = 1; return x && 1; }");

    assert!(ir.contains("logic.true"));
    assert!(ir.contains("logic.false"));
    assert!(ir.contains("phi"));
    assert!(!ir.contains("logic.result"));
}

#[test]
fn lowered_virtual_registers_are_strict_ssa() {
    let program =
        lower_program("int main() { int x = 1; int y = x && 1; if (y) { x = 2; } return x + y; }");

    for function in &program.functions {
        let mut defs = function.params.iter().copied().collect::<HashSet<_>>();
        for block in &function.blocks {
            for inst in &block.insts {
                for def in inst.defs() {
                    assert!(
                        defs.insert(def),
                        "`{}` is defined more than once in `{}`",
                        def,
                        function.label
                    );
                }
            }
        }
    }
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
    let text = generate_ir_text(&program).unwrap();

    assert!(text.contains("global @g .data"));
    assert!(text.contains(".word 1"));
    assert!(text.contains("mul"));
    assert!(text.contains("load @g"));
}

#[test]
fn lower_pointer_dereference() {
    let ir = lower("int first(int values[]) { *values = 2; return *values; }");

    assert!(ir.contains("source values.0: 4 bytes"));
    assert!(ir.contains("store 2"));
    assert!(ir.contains("load"));
}

#[test]
fn lower_indexing_with_typed_pointer_ops() {
    let ir = lower("int pick(int values[], int matrix[][2]) { return values[1] + matrix[1][1]; }");

    assert!(ir.contains("mul"));
    assert!(ir.contains("add"));
}

#[test]
fn lower_assignment_and_comma_lvalues() {
    let ir = lower(
        "int main() { int lhs = 0; int rhs = 3; (lhs = rhs) = 1; (0, lhs) = 2; return lhs; }",
    );

    assert!(ir.matches("store").count() >= 4);
    assert!(ir.contains("store 1"));
    assert!(ir.contains("store 2"));
}

#[test]
fn lower_discarded_function_identifier() {
    let ir = lower("int f() { return 1; } int main() { f; return 0; }");

    assert!(ir.contains("fun @f("));
    assert!(ir.contains("fun @main("));
}

#[test]
fn lower_alloc_names_with_unique_suffixes() {
    let ir = lower("int main(int x) { int x = 1; { int x = 2; return x; } }");

    assert!(ir.contains("source x.0: 4 bytes"));
    assert!(ir.contains("source x.1: 4 bytes"));
    assert!(ir.contains("source x.2: 4 bytes"));
}
