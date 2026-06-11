use std::collections::{HashMap, HashSet};

use crate::backend::emit::emit_asm_program;
use crate::backend::peephole::optimize_asm_program;
use crate::backend::{
    AllocatedProgram, AsmFunction, AsmInst, AsmProgram, FunctionAllocation, Reg, RegLocation,
    generate_allocated_program, generate_riscv_program, generate_riscv_text,
};
use crate::frontend::lexer::Lexer;
use crate::frontend::parser::parse_comp_unit;
use crate::ir::{
    Address, BinaryOp, Block, BranchCond, CompareOp, Function, Inst, LoadSource, Mem, Operand,
    PhiIncoming, Program, Terminator, VirtualReg, generate_program_with_analysis,
};
use crate::opt::optimize_program;
use crate::sema::analyze_comp_unit;

fn lower(source: &str) -> String {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();
    let program = optimize_program(generate_program_with_analysis(&ast, analysis).unwrap());
    generate_riscv_text(&program).unwrap()
}

fn lower_ir(source: &str) -> crate::ir::Program {
    let tokens = Lexer::tokenize(source).unwrap();
    let unit = parse_comp_unit(tokens).unwrap();
    let (ast, analysis) = analyze_comp_unit(&unit).unwrap();
    optimize_program(generate_program_with_analysis(&ast, analysis).unwrap())
}

#[test]
fn lower_simple_function_to_riscv() {
    let asm = lower("int main() { int x = 1; return x + 2; }");

    assert!(asm.contains(".text"));
    assert!(asm.contains(".globl main"));
    assert!(asm.contains("main:"));
    assert!(asm.contains("ret"));
}

#[test]
fn lower_control_flow_to_riscv() {
    let asm = lower("int main() { int x = 0; while (x < 3 && x != 1) { x = x + 1; } return x; }");

    assert!(asm.contains("bge"));
    assert!(asm.contains("beq"));
    assert!(asm.contains("j .L"));
    assert!(asm.matches(".L").count() >= 3);
}

#[test]
fn lower_phi_short_circuit_value_to_riscv() {
    let asm = lower("int main(int x) { return x && 1; }");

    assert!(asm.contains("li"));
    assert!(asm.contains("bnez") || asm.contains("beqz"));
    assert!(asm.contains("ret"));
}

#[test]
fn lower_mem2reg_phi_on_conditional_edge_to_riscv() {
    let asm = lower(
        "int main() {
            int i = 0, sum = 0;
            while (i < 10) {
                if (i == 5) {
                    sum = sum + 1;
                } else {
                    sum = sum + i;
                }
                if (sum > 10) sum = sum - 1;
                i = i + 1;
            }
            return sum;
        }",
    );

    assert!(asm.contains(".Lmain.phi_edge.0"));
    assert!(asm.contains("ret"));
}

#[test]
fn emits_phi_edge_copies_as_parallel_assignments() {
    let old_a = VirtualReg(1);
    let old_b = VirtualReg(2);
    let new_a = VirtualReg(3);
    let new_b = VirtualReg(4);
    let program = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: "entry".to_string(),
                    insts: vec![
                        Inst::Load {
                            dst: old_a,
                            src: LoadSource::Imm(1),
                        },
                        Inst::Load {
                            dst: old_b,
                            src: LoadSource::Imm(2),
                        },
                    ],
                    terminator: Some(Terminator::Jump {
                        target: "header".to_string(),
                    }),
                },
                Block {
                    label: "header".to_string(),
                    insts: vec![
                        Inst::Phi {
                            dst: new_a,
                            incoming: PhiIncoming::from([(
                                "entry".to_string(),
                                Operand::Reg(old_a),
                            )]),
                        },
                        Inst::Phi {
                            dst: new_b,
                            incoming: PhiIncoming::from([(
                                "entry".to_string(),
                                Operand::Reg(old_b),
                            )]),
                        },
                    ],
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Reg(new_a)),
                    }),
                },
            ],
        }],
    };
    let allocations = AllocatedProgram {
        functions: HashMap::from([(
            "main".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (old_a, RegLocation::Phys(Reg::A1)),
                    (old_b, RegLocation::Phys(Reg::A0)),
                    (new_a, RegLocation::Phys(Reg::A0)),
                    (new_b, RegLocation::Phys(Reg::A1)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&program, &allocations)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("mv t0, a1\n  mv a1, a0\n  mv a0, t0"));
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
    let asm = lower(
        "const int g = 1; int main(int i) { int values[3]; values[1] = g; return values[i]; }",
    );

    assert!(asm.contains(".data"));
    assert!(asm.contains("g:"));
    assert!(
        asm.lines()
            .any(|line| line.trim_start().starts_with("li ") && line.trim_end().ends_with(", 1"))
    );
    assert!(asm.contains("add"));
    assert!(asm.contains("lw"));
}

#[test]
fn lower_array_zero_initializers_to_loop() {
    let asm = lower("int main() { int values[100] = {1}; return values[0]; }");

    assert!(asm.contains("_zero."));
    assert!(
        asm.lines()
            .any(|line| line.trim_start().starts_with("sw zero, 4("))
    );
    assert!(asm.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("bnez ") && line.contains(".Lmain.entry_zero.")
    }));
    assert!(asm.matches("sw zero").count() < 10);
}

#[test]
fn lowered_ir_preserves_basic_blocks() {
    let lowered =
        lower_ir("int main(int x) { int y = 0; if (x) { y = x; } else { y = x + 1; } return y; }");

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
    let lowered = lower_ir(
        "int add1(int x) { return x + 1; } int main() { int y[1]; y[0] = 0; return add1(y[0]); }",
    );

    let main = lowered
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    assert!(main.params.is_empty());
    assert_eq!(main.objects.len(), 1);
    assert_eq!(main.objects[0].name, "y");
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| block.insts.iter())
            .any(|inst| matches!(inst, Inst::Call { .. }))
    );
    assert!(
        main.blocks
            .iter()
            .any(|block| matches!(block.terminator, Some(Terminator::Ret { .. })))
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
    let ir = lower_ir("int main(int x) { int y = 2; return x + y; }");
    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert!(
        main.locations
            .values()
            .any(|location| matches!(location, RegLocation::Phys(_)))
    );
}

#[test]
fn emitter_uses_allocated_registers_for_binary_operands() {
    let lhs = VirtualReg(0);
    let rhs = VirtualReg(1);
    let dst = VirtualReg(2);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "sum".to_string(),
            params: vec![lhs, rhs],
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lsum_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Add,
                    dst,
                    lhs: Operand::Reg(lhs),
                    rhs: Operand::Reg(rhs),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "sum".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (lhs, RegLocation::Phys(Reg::A2)),
                    (rhs, RegLocation::Phys(Reg::A3)),
                    (dst, RegLocation::Phys(Reg::A4)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("add a4, a2, a3"));
    assert!(!asm.contains("add t0, t0, t1"));
}

#[test]
fn emitter_uses_addi_for_rhs_immediate_add() {
    let lhs = VirtualReg(0);
    let dst = VirtualReg(1);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "add_imm".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Ladd_imm_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Add,
                    dst,
                    lhs: Operand::Reg(lhs),
                    rhs: Operand::Imm(7),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "add_imm".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (lhs, RegLocation::Phys(Reg::A1)),
                    (dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("addi a0, a1, 7"));
    assert!(!asm.lines().any(|line| line.trim_start().starts_with("li ")));
    assert!(!asm.contains("add a0, a1,"));
}

#[test]
fn emitter_uses_addi_for_lhs_immediate_add() {
    let rhs = VirtualReg(0);
    let dst = VirtualReg(1);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "add_imm".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Ladd_imm_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Add,
                    dst,
                    lhs: Operand::Imm(7),
                    rhs: Operand::Reg(rhs),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "add_imm".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (rhs, RegLocation::Phys(Reg::A1)),
                    (dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("addi a0, a1, 7"));
    assert!(!asm.lines().any(|line| line.trim_start().starts_with("li ")));
    assert!(!asm.contains("add a0, a1,"));
}

#[test]
fn emitter_keeps_in_place_add_zero_for_later_peephole() {
    let value = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "add_zero".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Ladd_zero_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Add,
                    dst: value,
                    lhs: Operand::Reg(value),
                    rhs: Operand::Imm(0),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(value)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "add_zero".to_string(),
            FunctionAllocation {
                locations: HashMap::from([(value, RegLocation::Phys(Reg::A0))]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("addi a0, a0, 0"));
    assert!(!asm.contains("mv a0, a0"));
}

#[test]
fn peephole_removes_noop_immediate_self_ops() {
    let program = AsmProgram {
        globals: Vec::new(),
        functions: vec![AsmFunction {
            label: "noop".to_string(),
            prologue: vec![
                AsmInst::Mv {
                    rd: Reg::S0,
                    rs: Reg::S0,
                },
                AsmInst::Addi {
                    rd: Reg::Sp,
                    rs: Reg::Sp,
                    imm: 0,
                },
                AsmInst::Addi {
                    rd: Reg::A0,
                    rs: Reg::A1,
                    imm: 0,
                },
            ],
            body: vec![
                AsmInst::Label(".Lnoop_entry".to_string()),
                AsmInst::Ori {
                    rd: Reg::A2,
                    rs: Reg::A2,
                    imm: 0,
                },
                AsmInst::Xori {
                    rd: Reg::A3,
                    rs: Reg::A3,
                    imm: 0,
                },
                AsmInst::Slli {
                    rd: Reg::A4,
                    rs: Reg::A4,
                    imm: 0,
                },
                AsmInst::Srli {
                    rd: Reg::A5,
                    rs: Reg::A6,
                    imm: 0,
                },
                AsmInst::Srai {
                    rd: Reg::A7,
                    rs: Reg::S0,
                    imm: 0,
                },
                AsmInst::Add {
                    rd: Reg::S1,
                    rs1: Reg::S2,
                    rs2: Reg::Zero,
                },
                AsmInst::Add {
                    rd: Reg::S3,
                    rs1: Reg::Zero,
                    rs2: Reg::S4,
                },
                AsmInst::Sub {
                    rd: Reg::S5,
                    rs1: Reg::S6,
                    rs2: Reg::Zero,
                },
                AsmInst::Or {
                    rd: Reg::T3,
                    rs1: Reg::T4,
                    rs2: Reg::Zero,
                },
                AsmInst::Xor {
                    rd: Reg::T5,
                    rs1: Reg::Zero,
                    rs2: Reg::T6,
                },
                AsmInst::Xori {
                    rd: Reg::A4,
                    rs: Reg::A4,
                    imm: 1,
                },
                AsmInst::Ret,
            ],
        }],
    };

    let asm = optimize_asm_program(program).to_text().unwrap();

    assert!(!asm.contains("addi sp, sp, 0"));
    assert!(!asm.contains("mv s0, s0"));
    assert!(!asm.contains("ori a2, a2, 0"));
    assert!(!asm.contains("xori a3, a3, 0"));
    assert!(!asm.contains("slli a4, a4, 0"));
    assert!(!asm.contains("srli a5, a6, 0"));
    assert!(!asm.contains("srai a7, s0, 0"));
    assert!(!asm.contains("add s1, s2, zero"));
    assert!(!asm.contains("add s3, zero, s4"));
    assert!(!asm.contains("sub s5, s6, zero"));
    assert!(!asm.contains("or t3, t4, zero"));
    assert!(!asm.contains("xor t5, zero, t6"));
    assert!(asm.contains("mv a0, a1"));
    assert!(asm.contains("mv a5, a6"));
    assert!(asm.contains("mv a7, s0"));
    assert!(asm.contains("mv s1, s2"));
    assert!(asm.contains("mv s3, s4"));
    assert!(asm.contains("mv s5, s6"));
    assert!(asm.contains("mv t3, t4"));
    assert!(asm.contains("mv t5, t6"));
    assert!(asm.contains("xori a4, a4, 1"));
    assert!(asm.contains(".Lnoop_entry:"));
    assert!(asm.contains("ret"));
}

#[test]
fn backend_pipeline_runs_peephole() {
    let value = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "add_zero".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Ladd_zero_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Add,
                    dst: value,
                    lhs: Operand::Reg(value),
                    rhs: Operand::Imm(0),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(value)),
                }),
            }],
        }],
    };

    let asm = generate_riscv_program(&ir).unwrap().to_text().unwrap();

    assert!(!asm.contains("addi a0, a0, 0"));
    assert!(!asm.contains("mv a0, a0"));
    assert!(asm.contains(".Ladd_zero_entry:"));
    assert!(asm.contains("ret"));
}

#[test]
fn emitter_uses_immediate_bitwise_and_shift_insts() {
    let and_src = VirtualReg(0);
    let or_src = VirtualReg(1);
    let xor_src = VirtualReg(2);
    let shl_src = VirtualReg(3);
    let shr_src = VirtualReg(4);
    let sar_src = VirtualReg(5);
    let and_dst = VirtualReg(6);
    let or_dst = VirtualReg(7);
    let xor_dst = VirtualReg(8);
    let shl_dst = VirtualReg(9);
    let shr_dst = VirtualReg(10);
    let sar_dst = VirtualReg(11);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "bits".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lbits_entry".to_string(),
                insts: vec![
                    Inst::Binary {
                        op: BinaryOp::And,
                        dst: and_dst,
                        lhs: Operand::Reg(and_src),
                        rhs: Operand::Imm(15),
                    },
                    Inst::Binary {
                        op: BinaryOp::Or,
                        dst: or_dst,
                        lhs: Operand::Imm(16),
                        rhs: Operand::Reg(or_src),
                    },
                    Inst::Binary {
                        op: BinaryOp::Xor,
                        dst: xor_dst,
                        lhs: Operand::Reg(xor_src),
                        rhs: Operand::Imm(17),
                    },
                    Inst::Binary {
                        op: BinaryOp::Shl,
                        dst: shl_dst,
                        lhs: Operand::Reg(shl_src),
                        rhs: Operand::Imm(3),
                    },
                    Inst::Binary {
                        op: BinaryOp::Shr,
                        dst: shr_dst,
                        lhs: Operand::Reg(shr_src),
                        rhs: Operand::Imm(4),
                    },
                    Inst::Binary {
                        op: BinaryOp::Sar,
                        dst: sar_dst,
                        lhs: Operand::Reg(sar_src),
                        rhs: Operand::Imm(5),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(sar_dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "bits".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (and_src, RegLocation::Phys(Reg::A1)),
                    (or_src, RegLocation::Phys(Reg::A2)),
                    (xor_src, RegLocation::Phys(Reg::A3)),
                    (shl_src, RegLocation::Phys(Reg::A4)),
                    (shr_src, RegLocation::Phys(Reg::A5)),
                    (sar_src, RegLocation::Phys(Reg::A6)),
                    (and_dst, RegLocation::Phys(Reg::A0)),
                    (or_dst, RegLocation::Phys(Reg::A0)),
                    (xor_dst, RegLocation::Phys(Reg::A0)),
                    (shl_dst, RegLocation::Phys(Reg::A0)),
                    (shr_dst, RegLocation::Phys(Reg::A0)),
                    (sar_dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("andi a0, a1, 15"));
    assert!(asm.contains("ori a0, a2, 16"));
    assert!(asm.contains("xori a0, a3, 17"));
    assert!(asm.contains("slli a0, a4, 3"));
    assert!(asm.contains("srli a0, a5, 4"));
    assert!(asm.contains("srai a0, a6, 5"));
    assert!(!asm.lines().any(|line| line.trim_start().starts_with("li ")));
    assert!(!asm.contains("and a0, a1,"));
    assert!(!asm.contains("or a0,"));
    assert!(!asm.contains("xor a0, a3,"));
    assert!(!asm.contains("sll a0, a4,"));
    assert!(!asm.contains("srl a0, a5,"));
    assert!(!asm.contains("sra a0, a6,"));
}

#[test]
fn emitter_strength_reduces_constant_arithmetic() {
    let mul_pos_src = VirtualReg(0);
    let mul_neg_src = VirtualReg(1);
    let div_neg_src = VirtualReg(2);
    let rem_neg_src = VirtualReg(3);
    let mul_pos_dst = VirtualReg(4);
    let mul_neg_dst = VirtualReg(5);
    let div_neg_dst = VirtualReg(6);
    let rem_neg_dst = VirtualReg(7);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "scale".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lscale_entry".to_string(),
                insts: vec![
                    Inst::Binary {
                        op: BinaryOp::Mul,
                        dst: mul_pos_dst,
                        lhs: Operand::Reg(mul_pos_src),
                        rhs: Operand::Imm(8),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mul,
                        dst: mul_neg_dst,
                        lhs: Operand::Reg(mul_neg_src),
                        rhs: Operand::Imm(-8),
                    },
                    Inst::Binary {
                        op: BinaryOp::Div,
                        dst: div_neg_dst,
                        lhs: Operand::Reg(div_neg_src),
                        rhs: Operand::Imm(-8),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mod,
                        dst: rem_neg_dst,
                        lhs: Operand::Reg(rem_neg_src),
                        rhs: Operand::Imm(-4),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(rem_neg_dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "scale".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (mul_pos_src, RegLocation::Phys(Reg::A1)),
                    (mul_neg_src, RegLocation::Phys(Reg::A2)),
                    (div_neg_src, RegLocation::Phys(Reg::A3)),
                    (rem_neg_src, RegLocation::Phys(Reg::A4)),
                    (mul_pos_dst, RegLocation::Phys(Reg::A0)),
                    (mul_neg_dst, RegLocation::Phys(Reg::A0)),
                    (div_neg_dst, RegLocation::Phys(Reg::A0)),
                    (rem_neg_dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("slli a0, a1, 3"));
    assert!(asm.contains("slli a0, a2, 3"));
    assert!(asm.contains("sub a0, zero, a0"));
    assert!(asm.contains("srai"));
    assert!(asm.contains("srli"));
    assert!(asm.contains("srai a0, a0, 3"));
    assert!(asm.contains("sub a0, zero, a0"));
    assert!(asm.contains("slli a0, a0, 2"));
    assert!(asm.contains("sub a0, a4, a0"));
    assert!(!asm.contains("mul "));
    assert!(!asm.contains("div "));
    assert!(!asm.contains("rem "));
}

#[test]
fn emitter_strength_reduces_non_power_constant_arithmetic() {
    let mul_pos_src = VirtualReg(0);
    let mul_neg_src = VirtualReg(1);
    let div_src = VirtualReg(2);
    let rem_src = VirtualReg(3);
    let mul_pos_dst = VirtualReg(4);
    let mul_neg_dst = VirtualReg(5);
    let div_dst = VirtualReg(6);
    let rem_dst = VirtualReg(7);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "constops".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lconstops_entry".to_string(),
                insts: vec![
                    Inst::Binary {
                        op: BinaryOp::Mul,
                        dst: mul_pos_dst,
                        lhs: Operand::Reg(mul_pos_src),
                        rhs: Operand::Imm(7),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mul,
                        dst: mul_neg_dst,
                        lhs: Operand::Reg(mul_neg_src),
                        rhs: Operand::Imm(-7),
                    },
                    Inst::Binary {
                        op: BinaryOp::Div,
                        dst: div_dst,
                        lhs: Operand::Reg(div_src),
                        rhs: Operand::Imm(7),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mod,
                        dst: rem_dst,
                        lhs: Operand::Reg(rem_src),
                        rhs: Operand::Imm(-7),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(rem_dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "constops".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (mul_pos_src, RegLocation::Phys(Reg::A1)),
                    (mul_neg_src, RegLocation::Phys(Reg::A2)),
                    (div_src, RegLocation::Phys(Reg::A3)),
                    (rem_src, RegLocation::Phys(Reg::A4)),
                    (mul_pos_dst, RegLocation::Phys(Reg::A0)),
                    (mul_neg_dst, RegLocation::Phys(Reg::A0)),
                    (div_dst, RegLocation::Phys(Reg::A0)),
                    (rem_dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("slli t0, t0, 3"));
    assert!(asm.contains("sub a0, t0, a1"));
    assert!(asm.contains("sub t0, zero, a2"));
    assert!(asm.contains("add a0, t0, a2"));
    assert!(asm.contains("mulh a0, a3,"));
    assert!(asm.contains("mulh a0, a4,"));
    assert!(!asm.contains("mul "));
    assert!(!asm.contains("div "));
    assert!(!asm.contains("rem "));
}

#[test]
fn emitter_uses_mul_when_csd_expansion_is_too_long() {
    let src = VirtualReg(0);
    let dst = VirtualReg(1);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "wide_csd".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lwide_csd_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Mul,
                    dst,
                    lhs: Operand::Reg(src),
                    rhs: Operand::Imm(85),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "wide_csd".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (src, RegLocation::Phys(Reg::A1)),
                    (dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("li t0, 85"));
    assert!(asm.contains("mul a0, a1, t0"));
}

#[test]
fn emitter_preserves_overlapping_dividend_in_power_of_two_reduction() {
    let src = VirtualReg(0);
    let div_dst = VirtualReg(1);
    let rem_dst = VirtualReg(2);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "overlap".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Loverlap_entry".to_string(),
                insts: vec![
                    Inst::Binary {
                        op: BinaryOp::Div,
                        dst: div_dst,
                        lhs: Operand::Reg(src),
                        rhs: Operand::Imm(8),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mod,
                        dst: rem_dst,
                        lhs: Operand::Reg(src),
                        rhs: Operand::Imm(4),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(rem_dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "overlap".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (src, RegLocation::Phys(Reg::A0)),
                    (div_dst, RegLocation::Phys(Reg::A0)),
                    (rem_dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("srai t0, a0, 31"));
    assert!(asm.contains("srai a0, t0, 3"));
    assert!(asm.contains("slli t1, t0, 2"));
    assert!(asm.contains("sub a0, a0, t1"));
    assert!(!asm.contains("div "));
    assert!(!asm.contains("rem "));
}

#[test]
fn emitter_preserves_overlapping_dividend_in_magic_reduction() {
    let src = VirtualReg(0);
    let div_dst = VirtualReg(1);
    let rem_dst = VirtualReg(2);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "magic_overlap".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lmagic_overlap_entry".to_string(),
                insts: vec![
                    Inst::Binary {
                        op: BinaryOp::Div,
                        dst: div_dst,
                        lhs: Operand::Reg(src),
                        rhs: Operand::Imm(7),
                    },
                    Inst::Binary {
                        op: BinaryOp::Mod,
                        dst: rem_dst,
                        lhs: Operand::Reg(src),
                        rhs: Operand::Imm(7),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(rem_dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "magic_overlap".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (src, RegLocation::Phys(Reg::A0)),
                    (div_dst, RegLocation::Phys(Reg::A0)),
                    (rem_dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("mulh t0, a0,"));
    assert!(asm.contains("add t0, t0, a0"));
    assert!(asm.contains("mv a0, t0"));
    assert!(asm.contains("sub a0, a0, t1"));
    assert!(!asm.contains("div "));
    assert!(!asm.contains("rem "));
}

#[test]
fn emitter_preserves_rhs_when_dst_register_overlaps() {
    let rhs = VirtualReg(0);
    let dst = VirtualReg(1);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "negate".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lnegate_entry".to_string(),
                insts: vec![Inst::Binary {
                    op: BinaryOp::Sub,
                    dst,
                    lhs: Operand::Imm(0),
                    rhs: Operand::Reg(rhs),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(dst)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "negate".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (rhs, RegLocation::Phys(Reg::A0)),
                    (dst, RegLocation::Phys(Reg::A0)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("sub a0, zero, a0"));
    assert!(!asm.contains("li t0, 0"));
    assert!(!asm.contains("sub a0, a0, a0"));
}

#[test]
fn emitter_materializes_zero_for_call_arguments() {
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "caller".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lcaller_entry".to_string(),
                insts: vec![Inst::Call {
                    dst: None,
                    callee: "callee".to_string(),
                    args: vec![Operand::Imm(0)],
                }],
                terminator: Some(Terminator::Ret { value: None }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "caller".to_string(),
            FunctionAllocation {
                locations: HashMap::new(),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("li a0, 0"));
    assert!(asm.contains("call callee"));
}

#[test]
fn emitter_preserves_store_source_when_stack_offset_needs_scratch() {
    let asm = lower(
        "int observe(); int main() { int values[1000]; int sum = 0; values[999] = sum; observe(); return sum; }",
    );

    assert!(!asm.contains("li t0, 0"));
    assert!(asm.contains("li t0, 3996\n  add a0, a0, t0\n  sw zero, 0(a0)"));
    assert!(!asm.contains("li t0, 4000\n  add t1, sp, t0\n  sw zero, 0(t1)"));
}

#[test]
fn emitter_preserves_store_source_when_pointer_offset_needs_scratch() {
    let base = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "store_far".to_string(),
            params: vec![base],
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lstore_far_entry".to_string(),
                insts: vec![Inst::Store {
                    dst: Address::Mem(Mem { base, offset: 4096 }),
                    src: Operand::Imm(7),
                }],
                terminator: Some(Terminator::Ret { value: None }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "store_far".to_string(),
            FunctionAllocation {
                locations: HashMap::from([(base, RegLocation::Phys(Reg::A0))]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("li t0, 7\n  li t2, 4096\n  add t1, a0, t2\n  sw t0, 0(t1)"));
    assert!(!asm.contains("li t0, 4096\n  add t1, t1, t0\n  sw t0, 0(t1)"));
}

#[test]
fn emitter_preserves_stack_argument_when_outgoing_offset_needs_scratch() {
    let args = (0..=520).map(Operand::Imm).collect::<Vec<_>>();
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "caller".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: ".Lcaller_entry".to_string(),
                insts: vec![Inst::Call {
                    dst: None,
                    callee: "many".to_string(),
                    args,
                }],
                terminator: Some(Terminator::Ret { value: None }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "caller".to_string(),
            FunctionAllocation {
                locations: HashMap::new(),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("li t0, 520\n  li t2, 2048\n  add t1, sp, t2\n  sw t0, 0(t1)"));
    assert!(!asm.contains("li t0, 2048\n  add t1, sp, t0\n  sw t0, 0(t1)"));
}

#[test]
fn emitter_inverts_branch_when_then_successor_falls_through() {
    let cond = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "select".to_string(),
            params: vec![cond],
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: ".Lselect_entry".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Branch {
                        cond: BranchCond::Truthy(Operand::Reg(cond)),
                        then_bb: ".Lselect_then".to_string(),
                        else_bb: ".Lselect_else".to_string(),
                    }),
                },
                Block {
                    label: ".Lselect_then".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(1)),
                    }),
                },
                Block {
                    label: ".Lselect_else".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(0)),
                    }),
                },
            ],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "select".to_string(),
            FunctionAllocation {
                locations: HashMap::from([(cond, RegLocation::Phys(Reg::A0))]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("beqz a0, .Lselect_else\n.Lselect_then:"));
    assert!(!asm.contains("bnez a0, .Lselect_then\n  j .Lselect_else"));
    assert!(!asm.contains("j .Lselect_else"));
    assert!(!asm.contains("_branch."));
}

#[test]
fn emitter_lowers_compare_branch_to_register_register_branch() {
    let lhs = VirtualReg(0);
    let rhs = VirtualReg(1);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "select".to_string(),
            params: vec![lhs, rhs],
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: ".Lselect_entry".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Branch {
                        cond: BranchCond::Compare {
                            op: CompareOp::Lt,
                            lhs: Operand::Reg(lhs),
                            rhs: Operand::Reg(rhs),
                        },
                        then_bb: ".Lselect_then".to_string(),
                        else_bb: ".Lselect_else".to_string(),
                    }),
                },
                Block {
                    label: ".Lselect_then".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(1)),
                    }),
                },
                Block {
                    label: ".Lselect_else".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(0)),
                    }),
                },
            ],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "select".to_string(),
            FunctionAllocation {
                locations: HashMap::from([
                    (lhs, RegLocation::Phys(Reg::A0)),
                    (rhs, RegLocation::Phys(Reg::A1)),
                ]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("bge a0, a1, .Lselect_else\n.Lselect_then:"));
    assert!(!asm.contains("blt a0, a1, .Lselect_then\n  j .Lselect_else"));
    assert!(!asm.contains("slt"));
    assert!(!asm.contains("bnez"));
}

#[test]
fn emitter_removes_jump_to_next_block() {
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "fall".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: ".Lfall_entry".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Jump {
                        target: ".Lfall_next".to_string(),
                    }),
                },
                Block {
                    label: ".Lfall_next".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(0)),
                    }),
                },
            ],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "fall".to_string(),
            FunctionAllocation {
                locations: HashMap::new(),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains(".Lfall_entry:"));
    assert!(asm.contains(".Lfall_next:"));
    assert!(!asm.contains("j .Lfall_next"));
}

#[test]
fn emitter_redirects_empty_block_targets_to_next_block() {
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "fall".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: ".Lfall_entry".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Jump {
                        target: ".Lfall_empty".to_string(),
                    }),
                },
                Block {
                    label: ".Lfall_empty".to_string(),
                    insts: Vec::new(),
                    terminator: None,
                },
                Block {
                    label: ".Lfall_next".to_string(),
                    insts: Vec::new(),
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(0)),
                    }),
                },
            ],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "fall".to_string(),
            FunctionAllocation {
                locations: HashMap::new(),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains(".Lfall_entry:"));
    assert!(asm.contains(".Lfall_empty:"));
    assert!(asm.contains(".Lfall_next:"));
    assert!(!asm.contains("j .Lfall_empty"));
    assert!(!asm.contains("j .Lfall_next"));
}

#[test]
fn emitter_expands_far_conditional_branch_after_layout() {
    let cond = VirtualReg(0);
    let mut blocks = vec![
        Block {
            label: ".Lselect_entry".to_string(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: ".Lselect_then".to_string(),
                else_bb: ".Lselect_else".to_string(),
            }),
        },
        Block {
            label: ".Lselect_else".to_string(),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Imm(0)),
            }),
        },
    ];
    for index in 0..900 {
        blocks.push(Block {
            label: format!(".Lselect_pad_{index}"),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Imm(index)),
            }),
        });
    }
    blocks.push(Block {
        label: ".Lselect_then".to_string(),
        insts: Vec::new(),
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Imm(1)),
        }),
    });

    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "select".to_string(),
            params: vec![cond],
            objects: Vec::new(),
            blocks,
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "select".to_string(),
            FunctionAllocation {
                locations: HashMap::from([(cond, RegLocation::Phys(Reg::A0))]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(
        asm.contains("beqz a0, .Lselect_long_branch.0\n  j .Lselect_then\n.Lselect_long_branch.0:")
    );
    assert!(!asm.contains("bnez a0, .Lselect_then\n.Lselect_else:"));
}

#[test]
fn backend_prefers_caller_saved_registers_first() {
    let value = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts: vec![Inst::Load {
                    dst: value,
                    src: LoadSource::Imm(1),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(value)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(main.location(value).unwrap(), RegLocation::Phys(Reg::A0));
    assert!(main.used_callee_saved.is_empty());
}

#[test]
fn backend_can_allocate_all_temporary_registers() {
    let values = (0..16).map(VirtualReg).collect::<Vec<_>>();
    let mut next = values.len() as u32;
    let mut insts = values
        .iter()
        .copied()
        .map(|dst| Inst::Load {
            dst,
            src: LoadSource::Imm(dst.index() as i32),
        })
        .collect::<Vec<_>>();
    let mut acc = values[0];
    for rhs in values.iter().copied().skip(1) {
        let dst = VirtualReg(next);
        next += 1;
        insts.push(Inst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(acc),
            rhs: Operand::Reg(rhs),
        });
        acc = dst;
    }
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts,
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(acc)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();
    let allocated_t_regs = main
        .locations
        .values()
        .filter_map(|location| match location {
            RegLocation::Phys(reg)
                if matches!(
                    reg,
                    Reg::T0 | Reg::T1 | Reg::T2 | Reg::T3 | Reg::T4 | Reg::T5 | Reg::T6
                ) =>
            {
                Some(*reg)
            }
            _ => None,
        })
        .collect::<HashSet<_>>();

    assert!(!allocated_t_regs.contains(&Reg::T0));
    assert!(!allocated_t_regs.contains(&Reg::T1));
    assert!(!allocated_t_regs.contains(&Reg::T2));
    assert!(allocated_t_regs.contains(&Reg::T3));
    assert!(allocated_t_regs.contains(&Reg::T4));
    assert!(allocated_t_regs.contains(&Reg::T5));
    assert!(allocated_t_regs.contains(&Reg::T6));
}

#[test]
fn backend_uses_callee_saved_registers_for_values_live_across_calls() {
    let value = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts: vec![
                    Inst::Load {
                        dst: value,
                        src: LoadSource::Imm(1),
                    },
                    Inst::Call {
                        dst: None,
                        callee: "touch".to_string(),
                        args: Vec::new(),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(value)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(main.location(value).unwrap(), RegLocation::Phys(Reg::S0));
    assert_eq!(main.used_callee_saved, vec![Reg::S0]);
}

#[test]
fn backend_coalesces_non_interfering_move() {
    let copied = VirtualReg(10);
    let moved = VirtualReg(0);
    let mut insts = vec![
        Inst::Load {
            dst: copied,
            src: LoadSource::Imm(1),
        },
        Inst::Call {
            dst: None,
            callee: "touch".to_string(),
            args: Vec::new(),
        },
    ];
    insts.extend((0..64).map(|_| Inst::Store {
        dst: Address::Global("sink".to_string()),
        src: Operand::Reg(copied),
    }));
    insts.push(Inst::Move {
        dst: moved,
        src: copied,
    });
    insts.push(Inst::Store {
        dst: Address::Global("sink".to_string()),
        src: Operand::Reg(moved),
    });
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts,
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Imm(0)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(
        main.location(copied).unwrap(),
        main.location(moved).unwrap()
    );
}

#[test]
fn backend_coalesces_phi_edge_copy() {
    let incoming = VirtualReg(10);
    let phi = VirtualReg(0);
    let mut entry_insts = vec![
        Inst::Load {
            dst: incoming,
            src: LoadSource::Imm(1),
        },
        Inst::Call {
            dst: None,
            callee: "touch".to_string(),
            args: Vec::new(),
        },
    ];
    entry_insts.extend((0..64).map(|_| Inst::Store {
        dst: Address::Global("sink".to_string()),
        src: Operand::Reg(incoming),
    }));
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![
                Block {
                    label: "entry".to_string(),
                    insts: entry_insts,
                    terminator: Some(Terminator::Jump {
                        target: "merge".to_string(),
                    }),
                },
                Block {
                    label: "merge".to_string(),
                    insts: vec![
                        Inst::Phi {
                            dst: phi,
                            incoming: PhiIncoming::from([(
                                "entry".to_string(),
                                Operand::Reg(incoming),
                            )]),
                        },
                        Inst::Store {
                            dst: Address::Global("sink".to_string()),
                            src: Operand::Reg(phi),
                        },
                    ],
                    terminator: Some(Terminator::Ret {
                        value: Some(Operand::Imm(0)),
                    }),
                },
            ],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(
        main.location(incoming).unwrap(),
        main.location(phi).unwrap()
    );
}

#[test]
fn backend_prefers_call_arg_register_over_move_partner() {
    let source = VirtualReg(10);
    let arg = VirtualReg(0);
    let insts = vec![
        Inst::Load {
            dst: source,
            src: LoadSource::Imm(1),
        },
        Inst::Call {
            dst: None,
            callee: "keep_source_across_call".to_string(),
            args: Vec::new(),
        },
        Inst::Move {
            dst: arg,
            src: source,
        },
        Inst::Call {
            dst: None,
            callee: "take_arg".to_string(),
            args: vec![Operand::Reg(arg)],
        },
    ];
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts,
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(source)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(main.location(source).unwrap(), RegLocation::Phys(Reg::S0));
    assert_eq!(main.location(arg).unwrap(), RegLocation::Phys(Reg::A0));
}

#[test]
fn backend_prefers_return_register_over_move_partner() {
    let source = VirtualReg(10);
    let returned = VirtualReg(0);
    let insts = vec![
        Inst::Load {
            dst: source,
            src: LoadSource::Imm(1),
        },
        Inst::Call {
            dst: None,
            callee: "keep_source_across_call".to_string(),
            args: Vec::new(),
        },
        Inst::Move {
            dst: returned,
            src: source,
        },
    ];
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts,
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(returned)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_eq!(main.location(source).unwrap(), RegLocation::Phys(Reg::S0));
    assert_eq!(main.location(returned).unwrap(), RegLocation::Phys(Reg::A0));
}

#[test]
fn backend_spill_heuristic_keeps_hot_value_in_register() {
    let values = (0..25).map(VirtualReg).collect::<Vec<_>>();
    let hot = values[24];
    let mut next = 25;
    let mut insts = values
        .iter()
        .copied()
        .map(|dst| Inst::Load {
            dst,
            src: LoadSource::Imm(dst.index() as i32),
        })
        .collect::<Vec<_>>();
    insts.extend((0..96).map(|_| Inst::Store {
        dst: Address::Global("sink".to_string()),
        src: Operand::Reg(hot),
    }));
    let mut acc = values[0];
    for rhs in values.iter().copied().skip(1) {
        let dst = VirtualReg(next);
        next += 1;
        insts.push(Inst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(acc),
            rhs: Operand::Reg(rhs),
        });
        acc = dst;
    }
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts,
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(acc)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert_ne!(main.location(hot).unwrap(), RegLocation::Spill);
}

#[test]
fn emitter_rematerializes_spilled_immediates_without_stack_slot() {
    let value = VirtualReg(0);
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts: vec![
                    Inst::Load {
                        dst: value,
                        src: LoadSource::Imm(42),
                    },
                    Inst::Store {
                        dst: Address::Global("sink".to_string()),
                        src: Operand::Reg(value),
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Imm(0)),
                }),
            }],
        }],
    };
    let allocation = AllocatedProgram {
        functions: HashMap::from([(
            "main".to_string(),
            FunctionAllocation {
                locations: HashMap::from([(value, RegLocation::Spill)]),
                used_callee_saved: Vec::new(),
            },
        )]),
    };

    let asm = emit_asm_program(&ir, &allocation)
        .unwrap()
        .to_text()
        .unwrap();

    assert!(asm.contains("li "));
    assert!(asm.contains(", 42"));
    assert!(!asm.contains("lw "));
}

#[test]
fn backend_blocks_stack_call_args_from_arg_registers() {
    let stack_arg = VirtualReg(0);
    let mut args = (1..=8).map(Operand::Imm).collect::<Vec<_>>();
    args.push(Operand::Reg(stack_arg));
    let ir = Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: vec![Block {
                label: "entry".to_string(),
                insts: vec![
                    Inst::Load {
                        dst: stack_arg,
                        src: LoadSource::Imm(9),
                    },
                    Inst::Call {
                        dst: None,
                        callee: "touch".to_string(),
                        args,
                    },
                ],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Imm(0)),
                }),
            }],
        }],
    };

    let allocation = generate_allocated_program(&ir).unwrap();
    let main = allocation.functions.get("main").unwrap();

    assert!(!matches!(
        main.location(stack_arg).unwrap(),
        RegLocation::Phys(
            Reg::A0 | Reg::A1 | Reg::A2 | Reg::A3 | Reg::A4 | Reg::A5 | Reg::A6 | Reg::A7
        )
    ));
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
