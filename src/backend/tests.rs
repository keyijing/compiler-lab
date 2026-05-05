use std::collections::HashSet;

use crate::backend::{RegLocation, generate_allocated_program, generate_riscv_text};
use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{Inst, generate_program_with_analysis};
use crate::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

fn lower(source: &str) -> String {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    generate_riscv_text(&program).unwrap()
}

fn lower_ir(source: &str) -> crate::ir::Program {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    generate_program_with_analysis(&ast, analysis).unwrap()
}

#[test]
fn lower_simple_function_to_riscv() {
    let asm = lower("int main() { int x = 1; return x + 2; }");

    assert!(asm.contains(".text"));
    assert!(asm.contains(".globl main"));
    assert!(asm.contains("main:"));
    assert!(asm.contains("addi sp, sp, -"));
    assert!(asm.contains("ret"));
}

#[test]
fn lower_control_flow_to_riscv() {
    let asm = lower("int main() { int x = 0; while (x < 3 && x != 1) { x = x + 1; } return x; }");

    assert!(asm.contains("bnez"));
    assert!(asm.contains("j .L"));
    assert!(asm.matches(".L").count() >= 3);
}

#[test]
fn lower_phi_short_circuit_value_to_riscv() {
    let asm = lower("int main() { int x = 1; return x && 1; }");

    assert!(asm.contains("li"));
    assert!(asm.contains("bnez"));
    assert!(asm.contains("ret"));
}

#[test]
fn lower_call_and_save_ra() {
    let asm = lower("int add1(int x) { return x + 1; } int main() { return add1(41); }");

    assert!(asm.contains("call add1"));
    assert!(asm.contains("sw ra"));
    assert!(asm.contains("lw ra"));
}

#[test]
fn lower_global_and_indexing_to_riscv() {
    let asm =
        lower("const int g = 1; int main() { int values[3]; values[1] = g; return values[1]; }");

    assert!(asm.contains(".data"));
    assert!(asm.contains("g:"));
    assert!(asm.contains("la t0, g") || asm.contains("la t1, g") || asm.contains("la t2, g"));
    assert!(asm.contains("mul"));
}

#[test]
fn lowered_ir_preserves_basic_blocks() {
    let lowered = lower_ir("int main() { int x = 0; if (x) { x = 1; } else { x = 2; } return x; }");

    let function = lowered
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    assert!(function.blocks.len() >= 3);
    let labels = function
        .blocks
        .iter()
        .map(|block| block.label.clone())
        .collect::<HashSet<_>>();
    assert_eq!(labels.len(), function.blocks.len());
}

#[test]
fn lowered_ir_tracks_objects_and_core_insts() {
    let lowered =
        lower_ir("int add1(int x) { return x + 1; } int main() { int y = 0; return add1(y); }");

    let main = lowered
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    assert!(main.params.is_empty());
    assert_eq!(main.objects.len(), 1);
    assert_eq!(main.objects[0].name, "y.1");
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::Call { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::Ret { .. }))
    );

    let add1 = lowered
        .functions
        .iter()
        .find(|function| function.label == "add1")
        .unwrap();
    assert_eq!(add1.params.len(), 1);
}

#[test]
fn lowered_ir_separates_address_materialization_from_memory_loads() {
    let lowered = lower_ir(
        "int first(int values[]) { return values[0]; } int main() { int values[1]; return first(values); }",
    );

    let main = lowered
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::AddrOf { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::Call { .. }))
    );

    let first = lowered
        .functions
        .iter()
        .find(|function| function.label == "first")
        .unwrap();
    assert!(
        first
            .blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::Load { .. }))
    );
}

#[test]
fn backend_allocates_physical_registers_before_emit() {
    let ir = lower_ir("int main() { int x = 1; int y = 2; return x + y; }");
    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert!(
        main.locations
            .values()
            .any(|location| matches!(location, RegLocation::Phys(_)))
    );
}

#[test]
fn backend_keeps_simultaneously_live_params_apart() {
    let ir = lower_ir("int sum(int x, int y) { return x + y; }");
    let function = ir
        .functions
        .iter()
        .find(|function| function.label == "sum")
        .unwrap();
    let allocation = generate_allocated_program(&ir).unwrap();
    let sum = allocation.functions.get("sum").unwrap();

    let lhs = sum.location(function.params[0]).unwrap();
    let rhs = sum.location(function.params[1]).unwrap();
    assert_ne!(lhs, rhs);
}
