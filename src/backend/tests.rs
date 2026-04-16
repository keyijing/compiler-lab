use crate::backend::{LoweredInst, generate_lowered_program, generate_riscv_text};
use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::generate_program_with_analysis;
use crate::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

fn lower(source: &str) -> String {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    generate_riscv_text(&program).unwrap()
}

fn lower_ir(source: &str) -> crate::backend::LoweredProgram {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let ast = normalize_comp_unit(&unit);
    let analysis = analyze_normalized_comp_unit(&ast).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    generate_lowered_program(&program).unwrap()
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
    assert!(
        function
            .blocks
            .iter()
            .all(|block| block.label.to_string().starts_with(".L"))
    );
    let mut labels = function
        .blocks
        .iter()
        .map(|block| block.label.to_string())
        .collect::<Vec<_>>();
    labels.sort();
    labels.dedup();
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
    assert_eq!(main.objects[0].symbol, "y");
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, LoweredInst::Call { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, LoweredInst::Ret { .. }))
    );

    let add1 = lowered
        .functions
        .iter()
        .find(|function| function.label == "add1")
        .unwrap();
    assert_eq!(add1.params.len(), 1);
}

#[test]
fn lowered_ir_uses_unified_load_for_addresses_and_memory() {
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
            .any(|inst| matches!(inst, LoweredInst::Load { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, LoweredInst::Call { .. }))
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
            .any(|inst| matches!(inst, LoweredInst::Load { .. }))
    );
}
