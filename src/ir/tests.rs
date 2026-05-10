use std::collections::HashSet;

use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{
    BinaryOp, Block, BlockPosition, ConstState, ConstValue, DataflowState, Function, Inst,
    InstPosition, LoadSource, Operand, PhiIncoming, Program, Terminator, VirtualReg,
    analyze_block_dataflow, analyze_dataflow, generate_ir_text, generate_program_with_analysis,
};
use crate::sema::analyze_comp_unit;

fn lower_program(source: &str) -> Program {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();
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
    assert!(ir.contains("source x: 4 bytes"));
    assert!(ir.contains("add"));
    assert!(ir.contains("ret"));
}

#[test]
fn lower_integer_literals_by_prefix() {
    let octal_ir = lower("int main() { return 01234; }");
    assert!(octal_ir.contains("ret 668"));

    let hex_ir = lower("int main() { return 0x133fAb; }");
    assert!(hex_ir.contains("ret 1261483"));
}

#[test]
fn lower_constant_expr_values_as_immediates() {
    let ir = lower("const int c = 3; int main() { int x = c + 4; return -c; }");

    assert!(ir.contains("store 7"));
    assert!(ir.contains("ret -3"));
}

#[test]
fn lower_comma_keeps_lhs_side_effects() {
    let ir = lower("int f(); int main() { return (f(), 1); }");

    assert!(ir.contains("call @f()"));
    assert!(ir.contains("ret 1"));
}

#[test]
fn lower_constant_assignment_keeps_store() {
    let ir = lower("int main() { int x = 0; return (x = 1) + 2; }");

    assert!(ir.contains("store 1"));
    assert!(ir.contains("ret 3"));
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
fn lower_short_circuit_assignment_uses_phi_value() {
    let ir = lower("int main() { int x = 1; int y = x && 1; return y; }");

    assert!(ir.contains("logic.true"));
    assert!(ir.contains("logic.false"));
    assert!(ir.contains("phi"));
    assert!(!ir.contains("store 1, y"));
    assert!(!ir.contains("store 0, y"));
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
fn lower_if_lays_out_then_else_before_end() {
    let program =
        lower_program("int main() { int x = 0; if (x) { x = 1; } else { x = 2; } return x; }");
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    let labels = main
        .blocks
        .iter()
        .map(|block| block.label.as_str())
        .collect::<Vec<_>>();
    let then_index = labels
        .iter()
        .position(|label| label.contains("if.then"))
        .unwrap();
    let else_index = labels
        .iter()
        .position(|label| label.contains("if.else"))
        .unwrap();
    let end_index = labels
        .iter()
        .position(|label| label.contains("if.end"))
        .unwrap();

    assert!(then_index < else_index);
    assert!(else_index < end_index);
}

#[test]
fn lower_if_with_terminal_branches_still_appends_end_block() {
    let program =
        lower_program("int main() { int x = 0; if (x) { return 1; } else { return 2; } }");
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();

    assert!(
        main.blocks
            .iter()
            .any(|block| block.label.contains("if.end"))
    );
}

#[test]
fn lower_while_lays_out_condition_rhs_body_end() {
    let program =
        lower_program("int main() { int x = 0; while (x < 3 && x != 1) { x = x + 1; } return x; }");
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    let labels = main
        .blocks
        .iter()
        .map(|block| block.label.as_str())
        .collect::<Vec<_>>();
    let cond_index = labels
        .iter()
        .position(|label| label.contains("while.cond"))
        .unwrap();
    let rhs_index = labels
        .iter()
        .position(|label| label.contains("land.rhs"))
        .unwrap();
    let body_index = labels
        .iter()
        .position(|label| label.contains("while.body"))
        .unwrap();
    let end_index = labels
        .iter()
        .position(|label| label.contains("while.end"))
        .unwrap();

    assert!(cond_index < rhs_index);
    assert!(rhs_index < body_index);
    assert!(body_index < end_index);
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
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();
    let program = generate_program_with_analysis(&ast, analysis).unwrap();
    let text = generate_ir_text(&program).unwrap();

    assert!(text.contains("global @g .data"));
    assert!(text.contains(".word 1"));
    assert!(text.contains("mul"));
    assert!(text.contains("load @g"));
}

#[test]
fn lower_array_initializers() {
    let ir = lower(
        "int g[4] = {1, 2}; int main() { int values[2][2] = {1, 2, {3}}; return values[1][0] + g[1]; }",
    );

    assert!(ir.contains("global @g .data"));
    assert!(ir.contains(".word 1"));
    assert!(ir.contains(".word 2"));
    assert!(ir.contains(".zero 8"));
    assert!(ir.contains("store 3"));
    assert!(ir.contains("zero 4"));
}

#[test]
fn lower_pointer_dereference() {
    let ir = lower("int first(int values[]) { *values = 2; return *values; }");

    assert!(ir.contains("source values: 4 bytes"));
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
    assert!(ir.contains("load &@f"));
}

#[test]
fn lower_calls_to_declared_external_functions() {
    let ir = lower("int ext(int x); int main() { return ext(7); }");

    assert!(ir.contains("fun @main("));
    assert!(!ir.contains("fun @ext("));
    assert!(ir.contains("call @ext(7)"));
}

#[test]
fn lower_declared_then_defined_function_once() {
    let program = lower_program("int f(); int f() { return 1; }");

    assert_eq!(program.functions.len(), 1);
    assert_eq!(program.functions[0].label, "f");
}

#[test]
fn lower_objects_keep_source_names_with_unique_ids() {
    let program = lower_program("int main(int x) { int x = 1; { int x = 2; return x; } }");
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    let names = main
        .objects
        .iter()
        .map(|object| object.name.as_str())
        .collect::<Vec<_>>();
    let ids = main
        .objects
        .iter()
        .map(|object| object.id)
        .collect::<HashSet<_>>();

    assert_eq!(names, vec!["x", "x", "x"]);
    assert_eq!(ids.len(), main.objects.len());
}

#[test]
fn liveness_tracks_instruction_boundaries() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let sum = VirtualReg(3);
    let function = Function {
        label: "main".into(),
        params: vec![lhs, rhs],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(sum)),
            }),
        }],
    };

    let dataflow = analyze_dataflow(&function).unwrap();
    let inst_dataflow = dataflow.insts.get(&InstPosition(0, 0)).unwrap();

    assert_eq!(&inst_dataflow.live_before, &HashSet::from([lhs, rhs]));
    assert_eq!(&inst_dataflow.live_after, &HashSet::from([sum]));
}

#[test]
fn dataflow_records_liveness_and_required_insts_per_instruction() {
    let live_input = VirtualReg(1);
    let live_sum = VirtualReg(2);
    let dead_value = VirtualReg(3);
    let function = Function {
        label: "main".into(),
        params: Vec::new(),
        objects: Vec::new(),
        blocks: vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: dead_value,
                    src: LoadSource::Imm(0),
                },
                Inst::Load {
                    dst: live_input,
                    src: LoadSource::Imm(1),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: live_sum,
                    lhs: Operand::Reg(live_input),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(live_sum)),
            }),
        }],
    };

    let dataflow = analyze_dataflow(&function).unwrap();
    let dead_position = InstPosition(0, 0);
    let input_position = InstPosition(0, 1);
    let sum_position = InstPosition(0, 2);

    assert!(!dataflow.insts.get(&dead_position).unwrap().required);
    assert!(dataflow.insts.get(&input_position).unwrap().required);
    assert!(dataflow.insts.get(&sum_position).unwrap().required);
    assert_eq!(
        &dataflow.insts.get(&sum_position).unwrap().live_before,
        &HashSet::from([live_input])
    );
    assert_eq!(
        &dataflow.insts.get(&sum_position).unwrap().live_after,
        &HashSet::from([live_sum])
    );
    let block_dataflow = dataflow.blocks.get(&BlockPosition(0)).unwrap();
    assert!(block_dataflow.input.live.is_empty());
    assert!(block_dataflow.output.live.is_empty());
    assert!(block_dataflow.input.required.is_empty());
    assert!(block_dataflow.output.required.is_empty());
}

#[test]
fn dataflow_records_constants_on_blocks_and_instructions() {
    let one = VirtualReg(1);
    let sum = VirtualReg(2);
    let function = Function {
        label: "main".into(),
        params: Vec::new(),
        objects: Vec::new(),
        blocks: vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: one,
                    src: LoadSource::Imm(1),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: sum,
                    lhs: Operand::Reg(one),
                    rhs: Operand::Imm(2),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(sum)),
            }),
        }],
    };

    let dataflow = analyze_dataflow(&function).unwrap();

    assert_eq!(
        dataflow
            .insts
            .get(&InstPosition(0, 1))
            .unwrap()
            .const_before
            .value(one),
        ConstValue::Const(1)
    );
    assert_eq!(
        dataflow
            .insts
            .get(&InstPosition(0, 1))
            .unwrap()
            .const_after
            .value(sum),
        ConstValue::Const(3)
    );
    assert_eq!(
        dataflow
            .blocks
            .get(&BlockPosition(0))
            .unwrap()
            .output
            .constants
            .value(sum),
        ConstValue::Const(3)
    );
}

#[test]
fn analyze_block_dataflow_combines_split_analyses() {
    let input = VirtualReg(1);
    let sum = VirtualReg(2);
    let block = Block {
        label: "entry".into(),
        insts: vec![Inst::Binary {
            op: BinaryOp::Add,
            dst: sum,
            lhs: Operand::Reg(input),
            rhs: Operand::Imm(2),
        }],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(sum)),
        }),
    };
    let mut constants = ConstState::default();
    constants.values.insert(input, ConstValue::Const(4));

    let (block_dataflow, insts) = analyze_block_dataflow(
        &block,
        vec![DataflowState {
            constants,
            ..DataflowState::default()
        }],
        Vec::new(),
    );

    assert_eq!(insts.len(), 1);
    assert_eq!(insts[0].const_before.value(input), ConstValue::Const(4));
    assert_eq!(insts[0].const_after.value(sum), ConstValue::Const(6));
    assert_eq!(&insts[0].live_before, &HashSet::from([input]));
    assert_eq!(&insts[0].live_after, &HashSet::from([sum]));
    assert!(insts[0].required);
    assert_eq!(
        block_dataflow.output.constants.value(sum),
        ConstValue::Const(6)
    );
}

#[test]
fn liveness_tracks_phi_uses_on_predecessor_edges() {
    let cond = VirtualReg(1);
    let incoming = VirtualReg(2);
    let merged = VirtualReg(3);
    let function = Function {
        label: "main".into(),
        params: vec![cond],
        objects: Vec::new(),
        blocks: vec![
            Block {
                label: "entry".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: Operand::Reg(cond),
                    then_bb: "then".into(),
                    else_bb: "else".into(),
                }),
            },
            Block {
                label: "then".into(),
                insts: vec![Inst::Load {
                    dst: incoming,
                    src: LoadSource::Imm(1),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "else".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "merge".into(),
                insts: vec![Inst::Phi {
                    dst: merged,
                    incoming: vec![
                        PhiIncoming {
                            pred: "then".into(),
                            value: Operand::Reg(incoming),
                        },
                        PhiIncoming {
                            pred: "else".into(),
                            value: Operand::Imm(0),
                        },
                    ],
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(merged)),
                }),
            },
        ],
    };

    let dataflow = analyze_dataflow(&function).unwrap();

    assert!(
        dataflow
            .insts
            .get(&InstPosition(1, 0))
            .unwrap()
            .live_after
            .contains(&incoming)
    );
    assert_eq!(
        &dataflow.insts.get(&InstPosition(3, 0)).unwrap().live_after,
        &HashSet::from([merged])
    );
    assert!(
        dataflow
            .insts
            .get(&InstPosition(3, 0))
            .unwrap()
            .live_before
            .is_empty()
    );
}
