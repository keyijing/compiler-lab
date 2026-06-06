use crate::ir::{
    Address, BinaryOp, Block, BranchCond, CompareOp, Data, Function, Global, Inst, LoadSource, Mem,
    Object, Operand, PhiIncoming, Program, Section, Terminator, VirtualReg,
};
use crate::opt::{cleanup, optimize_program, phi};

fn program_with_blocks(blocks: Vec<Block>) -> Program {
    Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".into(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks,
        }],
    }
}

fn program_with_objects(objects: Vec<Object>, blocks: Vec<Block>) -> Program {
    Program {
        globals: Vec::new(),
        functions: vec![Function {
            label: "main".into(),
            params: Vec::new(),
            objects,
            blocks,
        }],
    }
}

fn program_with_functions(functions: Vec<Function>) -> Program {
    Program {
        globals: Vec::new(),
        functions,
    }
}

fn program_with_globals(globals: Vec<Global>, blocks: Vec<Block>) -> Program {
    Program {
        globals,
        functions: vec![Function {
            label: "main".into(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks,
        }],
    }
}

fn scalar_global(label: &str, value: i32) -> Global {
    Global {
        section: Section::Data,
        align: 2,
        label: label.into(),
        data: vec![Data::Word(value)],
    }
}

fn object(id: u32, name: &str) -> Object {
    Object {
        id,
        name: name.into(),
        size: 4,
    }
}

#[test]
fn hoists_loop_invariant_pure_call() {
    let pure_param = VirtualReg(1);
    let pure_result = VirtualReg(2);
    let limit = VirtualReg(10);
    let index = VirtualReg(11);
    let call_result = VirtualReg(12);
    let next_index = VirtualReg(13);
    let cond = VirtualReg(14);
    let global_value = VirtualReg(15);
    let pure_function = Function {
        label: "pure".into(),
        params: vec![pure_param],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "pure_entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Mul,
                dst: pure_result,
                lhs: Operand::Reg(pure_param),
                rhs: Operand::Imm(2),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(pure_result)),
            }),
        }],
    };
    let main_function = Function {
        label: "main".into(),
        params: vec![limit],
        objects: Vec::new(),
        blocks: vec![
            empty_jump("entry", "loop"),
            Block {
                label: "loop".into(),
                insts: vec![
                    Inst::Phi {
                        dst: index,
                        incoming: PhiIncoming::from([
                            ("entry".into(), Operand::Imm(0)),
                            ("body".into(), Operand::Reg(next_index)),
                        ]),
                    },
                    Inst::Binary {
                        op: BinaryOp::Lt,
                        dst: cond,
                        lhs: Operand::Reg(index),
                        rhs: Operand::Reg(limit),
                    },
                ],
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "body".into(),
                    else_bb: "exit".into(),
                }),
            },
            Block {
                label: "body".into(),
                insts: vec![
                    Inst::Load {
                        dst: global_value,
                        src: LoadSource::Address(Address::Global("factor".into())),
                    },
                    Inst::Call {
                        dst: Some(call_result),
                        callee: "pure".into(),
                        args: vec![Operand::Reg(global_value)],
                    },
                    Inst::Store {
                        dst: Address::Global("sink".into()),
                        src: Operand::Reg(call_result),
                    },
                    Inst::Binary {
                        op: BinaryOp::Add,
                        dst: next_index,
                        lhs: Operand::Reg(index),
                        rhs: Operand::Imm(1),
                    },
                ],
                terminator: Some(Terminator::Jump {
                    target: "loop".into(),
                }),
            },
            ret("exit", 0),
        ],
    };
    let program = optimize_program(program_with_functions(vec![pure_function, main_function]));
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();

    assert!(matches!(
        main.blocks[0].insts.as_slice(),
        [
            Inst::Load {
                dst,
                src: LoadSource::Address(Address::Global(label)),
            },
            Inst::Call { callee, args, .. },
        ] if *dst == global_value
            && label == "factor"
            && callee == "pure"
            && args.as_slice() == [Operand::Reg(global_value)]
    ));
    let body = main
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();
    assert!(
        !body
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Call { callee, .. } if callee == "pure"))
    );
}

#[test]
fn does_not_hoist_loop_invariant_impure_call() {
    let touch_result = VirtualReg(1);
    let limit = VirtualReg(10);
    let index = VirtualReg(11);
    let call_result = VirtualReg(12);
    let next_index = VirtualReg(13);
    let cond = VirtualReg(14);
    let touch_function = Function {
        label: "touch".into(),
        params: Vec::new(),
        objects: Vec::new(),
        blocks: vec![Block {
            label: "touch_entry".into(),
            insts: vec![
                Inst::Load {
                    dst: touch_result,
                    src: LoadSource::Imm(1),
                },
                Inst::Store {
                    dst: Address::Global("side".into()),
                    src: Operand::Reg(touch_result),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(touch_result)),
            }),
        }],
    };
    let main_function = Function {
        label: "main".into(),
        params: vec![limit],
        objects: Vec::new(),
        blocks: vec![
            empty_jump("entry", "loop"),
            Block {
                label: "loop".into(),
                insts: vec![
                    Inst::Phi {
                        dst: index,
                        incoming: PhiIncoming::from([
                            ("entry".into(), Operand::Imm(0)),
                            ("body".into(), Operand::Reg(next_index)),
                        ]),
                    },
                    Inst::Binary {
                        op: BinaryOp::Lt,
                        dst: cond,
                        lhs: Operand::Reg(index),
                        rhs: Operand::Reg(limit),
                    },
                ],
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "body".into(),
                    else_bb: "exit".into(),
                }),
            },
            Block {
                label: "body".into(),
                insts: vec![
                    Inst::Call {
                        dst: Some(call_result),
                        callee: "touch".into(),
                        args: Vec::new(),
                    },
                    Inst::Store {
                        dst: Address::Global("sink".into()),
                        src: Operand::Reg(call_result),
                    },
                    Inst::Binary {
                        op: BinaryOp::Add,
                        dst: next_index,
                        lhs: Operand::Reg(index),
                        rhs: Operand::Imm(1),
                    },
                ],
                terminator: Some(Terminator::Jump {
                    target: "loop".into(),
                }),
            },
            ret("exit", 0),
        ],
    };
    let program = optimize_program(program_with_functions(vec![touch_function, main_function]));
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();
    let body = main
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(main.blocks[0].insts.is_empty());
    assert!(
        body.insts
            .iter()
            .any(|inst| matches!(inst, Inst::Call { callee, .. } if callee == "touch"))
    );
}

#[test]
fn strength_reduces_scaled_induction_variable() {
    let limit = VirtualReg(1);
    let index = VirtualReg(2);
    let cond = VirtualReg(3);
    let scaled = VirtualReg(4);
    let next_index = VirtualReg(5);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Imm(0)),
                        ("body".into(), Operand::Reg(next_index)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Mul,
                    dst: scaled,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(4),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(scaled),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_index,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.push(limit);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let body = function
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(!function.blocks.iter().any(|block| {
        block.insts.iter().any(
            |inst| matches!(inst, Inst::Binary { op: BinaryOp::Mul, dst, .. } if *dst == scaled),
        )
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Store {
                dst: Address::Global(label),
                src: Operand::Reg(reg),
            } if label == "sink" && *reg != scaled
        )
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Add,
                lhs: Operand::Reg(_),
                rhs: Operand::Imm(4),
                ..
            }
        )
    }));
}

#[test]
fn strength_reduces_offset_induction_with_param_init() {
    let start = VirtualReg(1);
    let limit = VirtualReg(2);
    let index = VirtualReg(3);
    let cond = VirtualReg(4);
    let biased = VirtualReg(5);
    let next_index = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Reg(start)),
                        ("body".into(), Operand::Reg(next_index)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: biased,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(12),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(biased),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_index,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(2),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.extend([start, limit]);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let entry = function
        .blocks
        .iter()
        .find(|block| block.label == "entry")
        .unwrap();
    let body = function
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(entry.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Add,
                lhs: Operand::Reg(reg),
                rhs: Operand::Imm(12),
                ..
            } if *reg == start
        )
    }));
    assert!(!function.blocks.iter().any(|block| {
        block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Binary { dst, .. } if *dst == biased))
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Add,
                lhs: Operand::Reg(_),
                rhs: Operand::Imm(2),
                ..
            }
        )
    }));
}

#[test]
fn strength_reduces_induction_with_invariant_offset() {
    let limit = VirtualReg(1);
    let bias = VirtualReg(2);
    let index = VirtualReg(3);
    let cond = VirtualReg(4);
    let biased = VirtualReg(5);
    let next_index = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Imm(0)),
                        ("body".into(), Operand::Reg(next_index)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: biased,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(bias),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(biased),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_index,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.extend([limit, bias]);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let loop_header = function
        .blocks
        .iter()
        .find(|block| block.label == "loop")
        .unwrap();
    let body = function
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(!function.blocks.iter().any(|block| {
        block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Binary { dst, .. } if *dst == biased))
    }));
    assert!(loop_header.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Phi { incoming, .. }
                if incoming.get("entry") == Some(&Operand::Reg(bias))
        )
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Store {
                dst: Address::Global(label),
                src: Operand::Reg(reg),
            } if label == "sink" && *reg != biased
        )
    }));
}

#[test]
fn strength_reduces_scaled_induction_with_invariant_offset() {
    let limit = VirtualReg(1);
    let bias = VirtualReg(2);
    let index = VirtualReg(3);
    let cond = VirtualReg(4);
    let biased = VirtualReg(5);
    let scaled = VirtualReg(6);
    let next_index = VirtualReg(7);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Imm(0)),
                        ("body".into(), Operand::Reg(next_index)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: biased,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(bias),
                },
                Inst::Binary {
                    op: BinaryOp::Mul,
                    dst: scaled,
                    lhs: Operand::Reg(biased),
                    rhs: Operand::Imm(4),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(scaled),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_index,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.extend([limit, bias]);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let entry = function
        .blocks
        .iter()
        .find(|block| block.label == "entry")
        .unwrap();
    let body = function
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(!function.blocks.iter().any(|block| {
        block.insts.iter().any(
            |inst| matches!(inst, Inst::Binary { dst, .. } if *dst == biased || *dst == scaled),
        )
    }));
    assert!(entry.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Mul,
                lhs: Operand::Reg(reg),
                rhs: Operand::Imm(4),
                ..
            } if *reg == bias
        )
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Add,
                lhs: Operand::Reg(_),
                rhs: Operand::Imm(4),
                ..
            }
        )
    }));
}

#[test]
fn strength_reduces_induction_with_invariant_scale() {
    let limit = VirtualReg(1);
    let stride = VirtualReg(2);
    let index = VirtualReg(3);
    let cond = VirtualReg(4);
    let scaled = VirtualReg(5);
    let next_index = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Imm(0)),
                        ("body".into(), Operand::Reg(next_index)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Mul,
                    dst: scaled,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(stride),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(scaled),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_index,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.extend([limit, stride]);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let body = function
        .blocks
        .iter()
        .find(|block| block.label == "body")
        .unwrap();

    assert!(!function.blocks.iter().any(|block| {
        block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Binary { dst, .. } if *dst == scaled))
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Binary {
                op: BinaryOp::Add,
                lhs: Operand::Reg(_),
                rhs: Operand::Reg(reg),
                ..
            } if *reg == stride
        )
    }));
    assert!(body.insts.iter().any(|inst| {
        matches!(
            inst,
            Inst::Store {
                dst: Address::Global(label),
                src: Operand::Reg(reg),
            } if label == "sink" && *reg != scaled
        )
    }));
}

#[test]
fn strength_reduces_invariant_scale_with_multiple_latches() {
    let limit = VirtualReg(1);
    let stride = VirtualReg(2);
    let flag = VirtualReg(3);
    let index = VirtualReg(4);
    let cond = VirtualReg(5);
    let scaled = VirtualReg(6);
    let next_skip = VirtualReg(7);
    let next_body = VirtualReg(8);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![
                Inst::Phi {
                    dst: index,
                    incoming: PhiIncoming::from([
                        ("entry".into(), Operand::Imm(0)),
                        ("skip".into(), Operand::Reg(next_skip)),
                        ("body".into(), Operand::Reg(next_body)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Lt,
                    dst: cond,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(limit),
                },
            ],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "dispatch".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "dispatch".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(flag)),
                then_bb: "skip".into(),
                else_bb: "body".into(),
            }),
        },
        Block {
            label: "skip".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: next_skip,
                lhs: Operand::Reg(index),
                rhs: Operand::Imm(1),
            }],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![
                Inst::Binary {
                    op: BinaryOp::Mul,
                    dst: scaled,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Reg(stride),
                },
                Inst::Store {
                    dst: Address::Global("sink".into()),
                    src: Operand::Reg(scaled),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: next_body,
                    lhs: Operand::Reg(index),
                    rhs: Operand::Imm(1),
                },
            ],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.extend([limit, stride, flag]);

    let program = optimize_program(program);
    let function = &program.functions[0];

    assert!(!function.blocks.iter().any(|block| {
        block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Binary { dst, .. } if *dst == scaled))
    }));
    for label in ["skip", "body"] {
        let block = function
            .blocks
            .iter()
            .find(|block| block.label == label)
            .unwrap();
        assert!(block.insts.iter().any(|inst| {
            matches!(
                inst,
                Inst::Binary {
                    op: BinaryOp::Add,
                    lhs: Operand::Reg(_),
                    rhs: Operand::Reg(reg),
                    ..
                } if *reg == stride
            )
        }));
    }
}

#[test]
fn cleanup_removes_objects_not_referenced_by_insts() {
    let unused = object(1, "unused");
    let loaded = object(2, "loaded");
    let addressed = object(3, "addressed");
    let stored = object(4, "stored");
    let zeroed = object(5, "zeroed");
    let load_reg = VirtualReg(1);
    let address_reg = VirtualReg(2);
    let mut program = program_with_objects(
        vec![
            unused.clone(),
            loaded.clone(),
            addressed.clone(),
            stored.clone(),
            zeroed.clone(),
        ],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: load_reg,
                    src: LoadSource::Address(Address::Object(loaded.clone())),
                },
                Inst::AddrOf {
                    dst: address_reg,
                    src: addressed.clone(),
                },
                Inst::Store {
                    dst: Address::Object(stored.clone()),
                    src: Operand::Imm(1),
                },
                Inst::Zero {
                    dst: Address::Object(zeroed.clone()),
                    size: 4,
                },
            ],
            terminator: Some(Terminator::Ret { value: None }),
        }],
    );

    assert!(cleanup::remove_unused_objects(&mut program));

    assert_eq!(
        program.functions[0].objects,
        vec![loaded, addressed, stored, zeroed]
    );
}

#[test]
fn optimize_removes_objects_after_mem2reg_eliminates_references() {
    let scalar = object(1, "x");
    let value = VirtualReg(1);
    let program = program_with_objects(
        vec![scalar.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(scalar.clone()),
                    src: Operand::Imm(9),
                },
                Inst::Load {
                    dst: value,
                    src: LoadSource::Address(Address::Object(scalar)),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(value)),
            }),
        }],
    );

    let program = optimize_program(program);

    assert!(program.functions[0].objects.is_empty());
}

fn empty_jump(label: &str, target: &str) -> Block {
    Block {
        label: label.into(),
        insts: Vec::new(),
        terminator: Some(Terminator::Jump {
            target: target.into(),
        }),
    }
}

fn ret(label: &str, value: i32) -> Block {
    Block {
        label: label.into(),
        insts: Vec::new(),
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Imm(value)),
        }),
    }
}

#[test]
fn removes_empty_blocks() {
    let program = program_with_blocks(vec![
        empty_jump("entry", "empty"),
        empty_jump("empty", "next"),
        ret("next", 0),
    ]);

    let program = optimize_program(program);

    let blocks = &program.functions[0].blocks;
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
    assert_eq!(
        blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(0))
        })
    );
}

#[test]
fn keeps_entry_block_even_when_empty_jump() {
    let program = program_with_blocks(vec![empty_jump("entry", "next"), ret("next", 0)]);

    let program = optimize_program(program);

    assert_eq!(program.functions[0].blocks[0].label, "entry");
    assert_eq!(program.functions[0].blocks.len(), 1);
}

#[test]
fn merges_entry_with_unique_successor_branch() {
    let cond = VirtualReg(1);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "next"),
        Block {
            label: "next".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        ret("then", 1),
        ret("else", 0),
    ]);
    program.functions[0].params.push(cond);

    let program = optimize_program(program);
    let blocks = &program.functions[0].blocks;

    assert_eq!(
        blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry", "then", "else"]
    );
    assert_eq!(
        blocks[0].terminator,
        Some(Terminator::Branch {
            cond: BranchCond::Truthy(Operand::Reg(cond)),
            then_bb: "then".into(),
            else_bb: "else".into(),
        })
    );
}

#[test]
fn merges_linear_block_with_instructions_and_return() {
    let value = VirtualReg(1);
    let program = program_with_blocks(vec![
        empty_jump("entry", "body"),
        Block {
            label: "body".into(),
            insts: vec![Inst::Load {
                dst: value,
                src: LoadSource::Imm(4),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(value)),
            }),
        },
    ]);

    let program = optimize_program(program);
    let blocks = &program.functions[0].blocks;

    assert_eq!(
        blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
    assert_eq!(
        blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(4))
        })
    );
}

#[test]
fn rewrites_successor_phi_when_merging_linear_block() {
    let cond = VirtualReg(1);
    let merged = VirtualReg(2);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "body"),
        Block {
            label: "body".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "merge".into(),
                else_bb: "side".into(),
            }),
        },
        empty_jump("side", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("body".into(), Operand::Imm(1)),
                    ("side".into(), Operand::Imm(2)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);
    program.functions[0].params.push(cond);

    assert!(cleanup::merge_linear_blocks(&mut program));

    let blocks = &program.functions[0].blocks;
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry", "side", "merge"]
    );
    assert_eq!(
        blocks[0].terminator,
        Some(Terminator::Branch {
            cond: BranchCond::Truthy(Operand::Reg(cond)),
            then_bb: "merge".into(),
            else_bb: "side".into(),
        })
    );
    let Inst::Phi { incoming, .. } = &blocks[2].insts[0] else {
        panic!("expected phi");
    };
    assert_eq!(incoming.get("entry"), Some(&Operand::Imm(1)));
    assert_eq!(incoming.get("side"), Some(&Operand::Imm(2)));
    assert!(!incoming.contains_key("body"));
}

#[test]
fn does_not_merge_linear_block_that_contains_phi() {
    let merged = VirtualReg(1);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([("entry".into(), Operand::Imm(1))]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    assert!(!cleanup::merge_linear_blocks(&mut program));
    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry", "merge"]
    );
}

#[test]
fn does_not_merge_when_successor_phi_would_get_duplicate_incoming() {
    let merged = VirtualReg(1);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "body"),
        empty_jump("body", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("entry".into(), Operand::Imm(1)),
                    ("body".into(), Operand::Imm(2)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    assert!(!cleanup::merge_linear_blocks(&mut program));
    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry", "body", "merge"]
    );
}

#[test]
fn removes_unreachable_blocks() {
    let program = program_with_blocks(vec![
        empty_jump("entry", "next"),
        ret("next", 0),
        ret("dead", 1),
    ]);

    let program = optimize_program(program);

    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
}

#[test]
fn removes_unreachable_phi_incoming_values() {
    let live = VirtualReg(1);
    let dead = VirtualReg(2);
    let merged = VirtualReg(3);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "merge"),
        Block {
            label: "dead".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("entry".into(), Operand::Reg(live)),
                    ("dead".into(), Operand::Reg(dead)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);
    program.functions[0].params.push(live);

    let program = optimize_program(program);

    let entry = &program.functions[0].blocks[0];
    assert!(entry.insts.is_empty());
    assert_eq!(
        entry.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(live))
        })
    );
}

#[test]
fn rewrites_phi_predecessor_for_single_pred_empty_jump() {
    let merged = VirtualReg(1);
    let program = program_with_blocks(vec![
        empty_jump("entry", "empty"),
        empty_jump("empty", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([("empty".into(), Operand::Imm(7))]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    let program = optimize_program(program);

    let blocks = &program.functions[0].blocks;
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
    assert!(blocks[0].insts.is_empty());
    assert_eq!(
        blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(7))
        })
    );
}

#[test]
fn keeps_multi_pred_empty_jump_before_phi_target() {
    let cond = VirtualReg(1);
    let merged = VirtualReg(2);
    let program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "empty".into(),
                else_bb: "other".into(),
            }),
        },
        empty_jump("other", "empty"),
        empty_jump("empty", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([("empty".into(), Operand::Imm(0))]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    let program = optimize_program(program);

    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
    assert_eq!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(0))
        })
    );
}

#[test]
fn removes_dead_pure_instruction_chains() {
    let first = VirtualReg(1);
    let second = VirtualReg(2);
    let program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Load {
                dst: first,
                src: LoadSource::Imm(1),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(first),
                rhs: Operand::Imm(2),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Imm(0)),
        }),
    }]);

    let program = optimize_program(program);

    assert!(program.functions[0].blocks[0].insts.is_empty());
}

#[test]
fn loops_until_dce_exposes_empty_blocks() {
    let dead = VirtualReg(1);
    let program = program_with_blocks(vec![
        empty_jump("entry", "middle"),
        Block {
            label: "middle".into(),
            insts: vec![Inst::Load {
                dst: dead,
                src: LoadSource::Imm(1),
            }],
            terminator: Some(Terminator::Jump {
                target: "exit".into(),
            }),
        },
        ret("exit", 0),
    ]);

    let program = optimize_program(program);

    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
}

#[test]
fn keeps_dead_call_result_for_side_effects() {
    let result = VirtualReg(1);
    let program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![Inst::Call {
            dst: Some(result),
            callee: "side_effect".into(),
            args: Vec::new(),
        }],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Imm(0)),
        }),
    }]);

    let program = optimize_program(program);

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [Inst::Call { callee, .. }] if callee == "side_effect"
    ));
}

#[test]
fn simplifies_identity_binary_inst_to_move_when_dst_differs() {
    let src = VirtualReg(1);
    let dst = VirtualReg(2);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![Inst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(src),
            rhs: Operand::Imm(0),
        }],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(dst)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::simplify::simplify_instructions(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [Inst::Move {
            dst: move_dst,
            src: move_src,
        }] if *move_dst == dst && *move_src == src
    ));
}

#[test]
fn simplifies_annihilating_binary_inst_to_constant() {
    let src = VirtualReg(1);
    let mul_rhs = VirtualReg(2);
    let mul_lhs = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: mul_rhs,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(0),
            },
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: mul_lhs,
                lhs: Operand::Imm(0),
                rhs: Operand::Reg(src),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(mul_rhs)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::simplify::simplify_instructions(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Load {
                dst: first_dst,
                src: LoadSource::Imm(0),
            },
            Inst::Load {
                dst: second_dst,
                src: LoadSource::Imm(0),
            },
        ] if *first_dst == mul_rhs && *second_dst == mul_lhs
    ));
}

#[test]
fn simplifies_mod_by_one_or_minus_one_to_zero() {
    let src = VirtualReg(1);
    let mod_one = VirtualReg(2);
    let mod_minus_one = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Mod,
                dst: mod_one,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(1),
            },
            Inst::Binary {
                op: BinaryOp::Mod,
                dst: mod_minus_one,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(-1),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(mod_minus_one)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::simplify::simplify_instructions(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Load {
                dst: first_dst,
                src: LoadSource::Imm(0),
            },
            Inst::Load {
                dst: second_dst,
                src: LoadSource::Imm(0),
            },
        ] if *first_dst == mod_one && *second_dst == mod_minus_one
    ));
}

#[test]
fn simplifies_negative_one_and_zero_division_cases() {
    let src = VirtualReg(1);
    let mul_rhs = VirtualReg(2);
    let mul_lhs = VirtualReg(3);
    let div_minus_one = VirtualReg(4);
    let div_zero = VirtualReg(5);
    let mod_zero = VirtualReg(6);
    let zero_div_reg = VirtualReg(7);
    let zero_div_nonzero = VirtualReg(8);
    let const_mod_zero = VirtualReg(9);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: mul_rhs,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(-1),
            },
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: mul_lhs,
                lhs: Operand::Imm(-1),
                rhs: Operand::Reg(src),
            },
            Inst::Binary {
                op: BinaryOp::Div,
                dst: div_minus_one,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(-1),
            },
            Inst::Binary {
                op: BinaryOp::Div,
                dst: div_zero,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(0),
            },
            Inst::Binary {
                op: BinaryOp::Mod,
                dst: mod_zero,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(0),
            },
            Inst::Binary {
                op: BinaryOp::Div,
                dst: zero_div_reg,
                lhs: Operand::Imm(0),
                rhs: Operand::Reg(src),
            },
            Inst::Binary {
                op: BinaryOp::Div,
                dst: zero_div_nonzero,
                lhs: Operand::Imm(0),
                rhs: Operand::Imm(7),
            },
            Inst::Binary {
                op: BinaryOp::Mod,
                dst: const_mod_zero,
                lhs: Operand::Imm(42),
                rhs: Operand::Imm(0),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(const_mod_zero)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::simplify::simplify_instructions(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: first_neg,
                lhs: Operand::Imm(0),
                rhs: Operand::Reg(first_src),
            },
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: second_neg,
                lhs: Operand::Imm(0),
                rhs: Operand::Reg(second_src),
            },
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: third_neg,
                lhs: Operand::Imm(0),
                rhs: Operand::Reg(third_src),
            },
            Inst::Load {
                dst: div_zero_dst,
                src: LoadSource::Imm(-1),
            },
            Inst::Move {
                dst: mod_zero_dst,
                src: mod_zero_src,
            },
            Inst::Load {
                dst: zero_div_reg_dst,
                src: LoadSource::Imm(0),
            },
            Inst::Load {
                dst: zero_div_nonzero_dst,
                src: LoadSource::Imm(0),
            },
            Inst::Load {
                dst: const_mod_zero_dst,
                src: LoadSource::Imm(42),
            },
        ] if *first_neg == mul_rhs
            && *first_src == src
            && *second_neg == mul_lhs
            && *second_src == src
            && *third_neg == div_minus_one
            && *third_src == src
            && *div_zero_dst == div_zero
            && *mod_zero_dst == mod_zero
            && *mod_zero_src == src
            && *zero_div_reg_dst == zero_div_reg
            && *zero_div_nonzero_dst == zero_div_nonzero
            && *const_mod_zero_dst == const_mod_zero
    ));
}

#[test]
fn simplifies_same_register_binary_inst() {
    let src = VirtualReg(1);
    let and_dst = VirtualReg(2);
    let sub_dst = VirtualReg(3);
    let eq_dst = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::And,
                dst: and_dst,
                lhs: Operand::Reg(src),
                rhs: Operand::Reg(src),
            },
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: sub_dst,
                lhs: Operand::Reg(src),
                rhs: Operand::Reg(src),
            },
            Inst::Binary {
                op: BinaryOp::Eq,
                dst: eq_dst,
                lhs: Operand::Reg(src),
                rhs: Operand::Reg(src),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(eq_dst)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::simplify::simplify_instructions(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Move { dst: move_dst, src: move_src },
            Inst::Load { dst: zero_dst, src: LoadSource::Imm(0) },
            Inst::Load { dst: one_dst, src: LoadSource::Imm(1) },
        ] if *move_dst == and_dst
            && *move_src == src
            && *zero_dst == sub_dst
            && *one_dst == eq_dst
    ));
}

#[test]
fn algebraic_simplify_combines_affine_offsets() {
    let src = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(4),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(first),
                rhs: Operand::Imm(5),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(super::algebraic_simplify::simplify_affine_registers(
        &mut program
    ));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first_dst,
                lhs: Operand::Reg(first_lhs),
                rhs: Operand::Imm(4),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second_dst,
                lhs: Operand::Reg(second_lhs),
                rhs: Operand::Imm(9),
            },
        ] if *first_dst == first
            && *first_lhs == src
            && *second_dst == second
            && *second_lhs == src
    ));
}

#[test]
fn algebraic_simplify_rewrites_single_use_scaled_offset() {
    let src = VirtualReg(1);
    let offset = VirtualReg(2);
    let result = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: offset,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(2),
            },
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: result,
                lhs: Operand::Reg(offset),
                rhs: Operand::Imm(3),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(result)),
        }),
    }]);
    program.functions[0].params.push(src);

    let program = optimize_program(program);

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: Operand::Reg(mul_lhs),
                rhs: Operand::Imm(3),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: add_dst,
                lhs: Operand::Reg(add_lhs),
                rhs: Operand::Imm(6),
            },
        ] if *mul_lhs == src && *add_dst == result && *add_lhs == *scaled
    ));
}

#[test]
fn algebraic_simplify_keeps_overflowing_offset_chain() {
    let src = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(i32::MAX),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(first),
                rhs: Operand::Imm(1),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(!super::algebraic_simplify::simplify_affine_registers(
        &mut program
    ));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary { dst: first_dst, .. },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second_dst,
                lhs: Operand::Reg(second_lhs),
                rhs: Operand::Imm(1),
            },
        ] if *first_dst == first && *second_dst == second && *second_lhs == first
    ));
}

#[test]
fn algebraic_simplify_folds_affine_offset_into_load_address() {
    let src = VirtualReg(1);
    let scaled = VirtualReg(2);
    let ptr = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(4),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: ptr,
                lhs: Operand::Reg(scaled),
                rhs: Operand::Imm(8),
            },
            Inst::Load {
                dst: loaded,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 12,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(loaded)),
        }),
    }]);
    program.functions[0].params.push(src);

    let program = optimize_program(program);

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: mul_dst,
                lhs: Operand::Reg(mul_lhs),
                rhs: Operand::Imm(4),
            },
            Inst::Load {
                dst: load_dst,
                src: LoadSource::Address(Address::Mem(Mem {
                    base,
                    offset: 20,
                })),
            },
        ] if *mul_dst == scaled
            && *mul_lhs == src
            && *load_dst == loaded
            && *base == scaled
    ));
}

#[test]
fn algebraic_simplify_folds_affine_offset_into_store_address() {
    let base = VirtualReg(1);
    let ptr = VirtualReg(2);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: ptr,
                lhs: Operand::Reg(base),
                rhs: Operand::Imm(4),
            },
            Inst::Store {
                dst: Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                }),
                src: Operand::Imm(2),
            },
        ],
        terminator: Some(Terminator::Ret { value: None }),
    }]);
    program.functions[0].params.push(base);

    let program = optimize_program(program);

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [Inst::Store {
            dst: Address::Mem(Mem {
                base: store_base,
                offset: 4,
            }),
            src: Operand::Imm(2),
        }] if *store_base == base
    ));
}

#[test]
fn algebraic_simplify_materializes_scaled_load_base_for_single_use_affine_reg() {
    let src = VirtualReg(1);
    let offset = VirtualReg(2);
    let ptr = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: offset,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(2),
            },
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: ptr,
                lhs: Operand::Reg(offset),
                rhs: Operand::Imm(3),
            },
            Inst::Load {
                dst: loaded,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 4,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(loaded)),
        }),
    }]);
    program.functions[0].params.push(src);

    let program = optimize_program(program);

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: Operand::Reg(mul_lhs),
                rhs: Operand::Imm(3),
            },
            Inst::Load {
                dst: load_dst,
                src: LoadSource::Address(Address::Mem(Mem {
                    base,
                    offset: 10,
                })),
            },
        ] if *mul_lhs == src && *load_dst == loaded && *base == *scaled
    ));
}

#[test]
fn algebraic_simplify_keeps_load_address_when_folded_offset_exceeds_i12() {
    let src = VirtualReg(1);
    let scaled = VirtualReg(2);
    let ptr = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: Operand::Reg(src),
                rhs: Operand::Imm(4),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: ptr,
                lhs: Operand::Reg(scaled),
                rhs: Operand::Imm(8),
            },
            Inst::Load {
                dst: loaded,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 2040,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(loaded)),
        }),
    }]);
    program.functions[0].params.push(src);

    assert!(!super::algebraic_simplify::simplify_affine_registers(
        &mut program
    ));

    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Binary { dst: scaled_dst, .. },
            Inst::Binary { dst: ptr_dst, .. },
            Inst::Load {
                dst: load_dst,
                src: LoadSource::Address(Address::Mem(Mem {
                    base,
                    offset: 2040,
                })),
            },
        ] if *scaled_dst == scaled && *ptr_dst == ptr && *load_dst == loaded && *base == ptr
    ));
}

#[test]
fn propagates_constants_used_by_phi_on_successor_edges() {
    let cond = VirtualReg(1);
    let incoming = VirtualReg(2);
    let merged = VirtualReg(3);
    let program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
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
        empty_jump("else", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("then".into(), Operand::Reg(incoming)),
                    ("else".into(), Operand::Imm(0)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    let program = optimize_program(program);
    let then_block = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "then")
        .unwrap();
    let merge_block = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    assert!(then_block.insts.is_empty());
    let [Inst::Phi { incoming, .. }] = merge_block.insts.as_slice() else {
        panic!("expected phi");
    };
    assert_eq!(incoming.get("then"), Some(&Operand::Imm(1)));
    assert_eq!(incoming.get("else"), Some(&Operand::Imm(0)));
}

#[test]
fn propagates_and_folds_constants_through_registers() {
    let one = VirtualReg(1);
    let sum = VirtualReg(2);
    let program = program_with_blocks(vec![Block {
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
    }]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.is_empty());
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(3))
        })
    );
}

#[test]
fn propagates_constants_through_scalar_objects() {
    let x = object(1, "x");
    let loaded = VirtualReg(1);
    let program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Imm(5),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.is_empty());
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(5))
        })
    );
}

#[test]
fn forwards_global_store_to_following_load() {
    let loaded = VirtualReg(1);
    let program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Imm(5),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [Inst::Store {
            dst: Address::Global(label),
            src: Operand::Imm(5),
        }] if label == "g"
    ));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(5))
        })
    );
}

#[test]
fn does_not_forward_global_load_across_impure_call() {
    let loaded = VirtualReg(1);
    let program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Imm(5),
                },
                Inst::Call {
                    dst: None,
                    callee: "touch".into(),
                    args: Vec::new(),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Global(label)),
        } if *dst == loaded && label == "g"
    )));
}

#[test]
fn forwards_global_load_across_indirect_store_to_distinct_global_base() {
    let ptr = VirtualReg(1);
    let addr = VirtualReg(2);
    let loaded = VirtualReg(3);
    let program = program_with_globals(
        vec![
            scalar_global("g", 0),
            Global {
                section: Section::Bss,
                align: 2,
                label: "arr".into(),
                data: vec![Data::Zero(16)],
            },
        ],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Imm(5),
                },
                Inst::Load {
                    dst: ptr,
                    src: LoadSource::Label("arr".into()),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: addr,
                    lhs: Operand::Reg(ptr),
                    rhs: Operand::Imm(4),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: addr,
                        offset: 0,
                    }),
                    src: Operand::Imm(9),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            src: LoadSource::Address(Address::Global(label)),
            ..
        } if label == "g"
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(5))
        })
    );
}

#[test]
fn forwards_global_load_after_indirect_store_to_same_global_base() {
    let ptr = VirtualReg(1);
    let loaded = VirtualReg(2);
    let program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: ptr,
                    src: LoadSource::Label("g".into()),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: ptr,
                        offset: 0,
                    }),
                    src: Operand::Imm(9),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            src: LoadSource::Address(Address::Global(label)),
            ..
        } if label == "g"
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(9))
        })
    );
}

#[test]
fn forwards_indirect_load_from_matching_global_offset() {
    let ptr = VirtualReg(1);
    let addr = VirtualReg(2);
    let loaded = VirtualReg(3);
    let program = program_with_globals(
        vec![Global {
            section: Section::Bss,
            align: 2,
            label: "arr".into(),
            data: vec![Data::Zero(16)],
        }],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: ptr,
                    src: LoadSource::Label("arr".into()),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: addr,
                    lhs: Operand::Reg(ptr),
                    rhs: Operand::Imm(4),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: addr,
                        offset: 0,
                    }),
                    src: Operand::Imm(7),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Mem(Mem {
                        base: ptr,
                        offset: 4,
                    })),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(_)),
        } if *dst == loaded
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(7))
        })
    );
}

#[test]
fn keeps_indirect_load_from_distinct_global_offset() {
    let ptr = VirtualReg(1);
    let addr = VirtualReg(2);
    let loaded = VirtualReg(3);
    let program = program_with_globals(
        vec![Global {
            section: Section::Bss,
            align: 2,
            label: "arr".into(),
            data: vec![Data::Zero(16)],
        }],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Load {
                    dst: ptr,
                    src: LoadSource::Label("arr".into()),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: addr,
                    lhs: Operand::Reg(ptr),
                    rhs: Operand::Imm(4),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: addr,
                        offset: 0,
                    }),
                    src: Operand::Imm(7),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Mem(Mem {
                        base: ptr,
                        offset: 0,
                    })),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(Mem { offset: 0, .. })),
        } if *dst == loaded
    )));
}

#[test]
fn forwards_repeated_indirect_load_from_same_unknown_base() {
    let ptr = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Load {
                dst: first,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
            Inst::Load {
                dst: second,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.push(ptr);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(Mem { base, offset: 0 })),
        } if *dst == first && *base == ptr
    )));
    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(_)),
        } if *dst == second
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn forwards_unknown_base_load_across_distinct_offset_store() {
    let ptr = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Load {
                dst: first,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
            Inst::Store {
                dst: Address::Mem(Mem {
                    base: ptr,
                    offset: 4,
                }),
                src: Operand::Imm(9),
            },
            Inst::Load {
                dst: second,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.push(ptr);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(_)),
        } if *dst == second
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn keeps_unknown_base_load_after_store_through_different_unknown_base() {
    let ptr = VirtualReg(1);
    let other = VirtualReg(2);
    let first = VirtualReg(3);
    let second = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Load {
                dst: first,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
            Inst::Store {
                dst: Address::Mem(Mem {
                    base: other,
                    offset: 0,
                }),
                src: Operand::Imm(9),
            },
            Inst::Load {
                dst: second,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: ptr,
                    offset: 0,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.extend([ptr, other]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Mem(Mem { base, offset: 0 })),
        } if *dst == second && *base == ptr
    )));
}

#[test]
fn keeps_global_load_after_indirect_store_through_unknown_base() {
    let ptr = VirtualReg(1);
    let loaded = VirtualReg(2);
    let mut program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Imm(5),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: ptr,
                        offset: 0,
                    }),
                    src: Operand::Imm(9),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );
    program.functions[0].params.push(ptr);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Global(label)),
        } if *dst == loaded && label == "g"
    )));
}

#[test]
fn forwards_repeated_global_load_after_impure_call() {
    let first = VirtualReg(1);
    let second = VirtualReg(2);
    let program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Call {
                    dst: None,
                    callee: "touch".into(),
                    args: Vec::new(),
                },
                Inst::Load {
                    dst: first,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
                Inst::Load {
                    dst: second,
                    src: LoadSource::Address(Address::Global("g".into())),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(second)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Global(label)),
        } if *dst == first && label == "g"
    )));
    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            dst,
            src: LoadSource::Address(Address::Global(label)),
        } if *dst == second && label == "g"
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn forwards_global_load_through_branch_phi() {
    let cond = VirtualReg(1);
    let then_value = VirtualReg(2);
    let else_value = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_globals(
        vec![scalar_global("g", 0)],
        vec![
            Block {
                label: "entry".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "then".into(),
                    else_bb: "else".into(),
                }),
            },
            Block {
                label: "then".into(),
                insts: vec![Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Reg(then_value),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "else".into(),
                insts: vec![Inst::Store {
                    dst: Address::Global("g".into()),
                    src: Operand::Reg(else_value),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "merge".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Global("g".into())),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0]
        .params
        .extend([cond, then_value, else_value]);

    let program = optimize_program(program);
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    let [Inst::Phi { dst, incoming }] = merge.insts.as_slice() else {
        panic!("expected global value phi");
    };
    assert_eq!(incoming.get("then"), Some(&Operand::Reg(then_value)));
    assert_eq!(incoming.get("else"), Some(&Operand::Reg(else_value)));
    assert_eq!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(*dst))
        })
    );
}

#[test]
fn removes_overwritten_object_stores() {
    let x = object(1, "x");
    let first = VirtualReg(1);
    let second = VirtualReg(2);
    let loaded = VirtualReg(3);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(first),
                },
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(second),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );
    program.functions[0].params.extend([first, second]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(block.insts.is_empty());
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(second))
        })
    );
}

#[test]
fn forwards_object_store_to_materialized_address_load() {
    let x = object(1, "x");
    let value = VirtualReg(1);
    let ptr = VirtualReg(2);
    let loaded = VirtualReg(3);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(value),
                },
                Inst::AddrOf {
                    dst: ptr,
                    src: x.clone(),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Mem(Mem {
                        base: ptr,
                        offset: 0,
                    })),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );
    program.functions[0].params.push(value);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(!block.insts.iter().any(|inst| matches!(
        inst,
        Inst::Load {
            src: LoadSource::Address(Address::Mem(_)),
            ..
        }
    )));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(value))
        })
    );
}

#[test]
fn keeps_object_store_before_call_that_may_read_it() {
    let x = object(1, "x");
    let value = VirtualReg(1);
    let ptr = VirtualReg(2);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(value),
                },
                Inst::AddrOf { dst: ptr, src: x },
                Inst::Call {
                    dst: None,
                    callee: "observe".into(),
                    args: vec![Operand::Reg(ptr)],
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Imm(0)),
            }),
        }],
    );
    program.functions[0].params.push(value);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [
            Inst::Store {
                dst: Address::Object(_),
                src: Operand::Reg(reg),
            },
            Inst::AddrOf { dst, .. },
            Inst::Call { args, .. },
        ] if *reg == value && *dst == ptr && args == &[Operand::Reg(ptr)]
    ));
}

#[test]
fn does_not_propagate_conflicting_object_constants() {
    let x = object(1, "x");
    let cond = VirtualReg(1);
    let loaded = VirtualReg(2);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![
            Block {
                label: "entry".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "then".into(),
                    else_bb: "else".into(),
                }),
            },
            Block {
                label: "then".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Imm(1),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "else".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Imm(2),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "merge".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0].params.push(cond);

    let program = optimize_program(program);
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    assert!(matches!(merge.insts.as_slice(), [Inst::Phi { .. }]));
    assert!(matches!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(_))
        })
    ));
}

#[test]
fn promotes_object_loads_through_branch_phi() {
    let x = object(1, "x");
    let cond = VirtualReg(1);
    let then_value = VirtualReg(2);
    let else_value = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![
            Block {
                label: "entry".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "then".into(),
                    else_bb: "else".into(),
                }),
            },
            Block {
                label: "then".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(then_value),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "else".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(else_value),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "merge".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0]
        .params
        .extend([cond, then_value, else_value]);

    let program = optimize_program(program);
    let function = &program.functions[0];
    let merge = function
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    let [Inst::Phi { dst, incoming }] = merge.insts.as_slice() else {
        panic!("expected promoted object phi");
    };
    assert_eq!(incoming.get("then"), Some(&Operand::Reg(then_value)));
    assert_eq!(incoming.get("else"), Some(&Operand::Reg(else_value)));
    assert_eq!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(*dst))
        })
    );
}

#[test]
fn promotes_loop_carried_object_value() {
    let x = object(1, "x");
    let cond = VirtualReg(1);
    let initial = VirtualReg(2);
    let next = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![
            Block {
                label: "entry".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(initial),
                }],
                terminator: Some(Terminator::Jump {
                    target: "header".into(),
                }),
            },
            Block {
                label: "header".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "body".into(),
                    else_bb: "exit".into(),
                }),
            },
            Block {
                label: "body".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(next),
                }],
                terminator: Some(Terminator::Jump {
                    target: "header".into(),
                }),
            },
            Block {
                label: "exit".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0].params.extend([cond, initial, next]);

    let program = optimize_program(program);
    let header = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "header")
        .unwrap();

    let [Inst::Phi { dst, incoming }] = header.insts.as_slice() else {
        panic!("expected loop-carried phi");
    };
    assert_eq!(incoming.get("entry"), Some(&Operand::Reg(initial)));
    assert_eq!(incoming.get("body"), Some(&Operand::Reg(next)));
    assert!(
        program.functions[0]
            .blocks
            .iter()
            .any(|block| block.terminator
                == Some(Terminator::Ret {
                    value: Some(Operand::Reg(*dst))
                }))
    );
}

#[test]
fn promotes_loop_carried_object_through_branch_with_matching_targets() {
    let x = object(1, "x");
    let cond = VirtualReg(1);
    let initial = VirtualReg(2);
    let next = VirtualReg(3);
    let loaded = VirtualReg(4);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![
            Block {
                label: "entry".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(initial),
                }],
                terminator: Some(Terminator::Jump {
                    target: "header".into(),
                }),
            },
            Block {
                label: "header".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "body".into(),
                    else_bb: "exit".into(),
                }),
            },
            Block {
                label: "body".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(next),
                }],
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "header".into(),
                    else_bb: "header".into(),
                }),
            },
            Block {
                label: "exit".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0].params.extend([cond, initial, next]);

    let program = optimize_program(program);
    let header = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "header")
        .unwrap();

    let [Inst::Phi { incoming, .. }] = header.insts.as_slice() else {
        panic!("expected loop-carried phi");
    };
    assert_eq!(incoming.get("entry"), Some(&Operand::Reg(initial)));
    assert_eq!(incoming.get("body"), Some(&Operand::Reg(next)));
}

#[test]
fn promotes_zeroed_object_to_constant() {
    let x = object(1, "x");
    let loaded = VirtualReg(1);
    let program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Zero {
                    dst: Address::Object(x.clone()),
                    size: 4,
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);

    assert!(program.functions[0].blocks[0].insts.is_empty());
    assert_eq!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(0))
        })
    );
}

#[test]
fn promotes_object_with_maybe_uninitialized_load() {
    let x = object(1, "x");
    let cond = VirtualReg(1);
    let value = VirtualReg(2);
    let loaded = VirtualReg(3);
    let mut program = program_with_objects(
        vec![x.clone()],
        vec![
            Block {
                label: "entry".into(),
                insts: Vec::new(),
                terminator: Some(Terminator::Branch {
                    cond: BranchCond::Truthy(Operand::Reg(cond)),
                    then_bb: "then".into(),
                    else_bb: "merge".into(),
                }),
            },
            Block {
                label: "then".into(),
                insts: vec![Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Reg(value),
                }],
                terminator: Some(Terminator::Jump {
                    target: "merge".into(),
                }),
            },
            Block {
                label: "merge".into(),
                insts: vec![Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                }],
                terminator: Some(Terminator::Ret {
                    value: Some(Operand::Reg(loaded)),
                }),
            },
        ],
    );
    program.functions[0].params.extend([cond, value]);

    let program = optimize_program(program);
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    assert!(!program.functions[0].blocks.iter().any(|block| {
        block.insts.iter().any(|inst| {
            matches!(
                inst,
                Inst::Load {
                    src: LoadSource::Address(Address::Object(_)),
                    ..
                } | Inst::Store {
                    dst: Address::Object(_),
                    ..
                } | Inst::Zero {
                    dst: Address::Object(_),
                    ..
                }
            )
        })
    }));
    assert!(matches!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(_) | Operand::Imm(_))
        })
    ));
}

#[test]
fn forwards_indirect_object_store_to_direct_load() {
    let x = object(1, "x");
    let ptr = VirtualReg(1);
    let loaded = VirtualReg(2);
    let program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Store {
                    dst: Address::Object(x.clone()),
                    src: Operand::Imm(5),
                },
                Inst::AddrOf {
                    dst: ptr,
                    src: x.clone(),
                },
                Inst::Store {
                    dst: Address::Mem(Mem {
                        base: ptr,
                        offset: 0,
                    }),
                    src: Operand::Imm(9),
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Object(x)),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(9))
        })
    );
}

#[test]
fn propagates_same_constant_through_phi() {
    let cond = VirtualReg(1);
    let merged = VirtualReg(2);
    let program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        empty_jump("then", "merge"),
        empty_jump("else", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("then".into(), Operand::Imm(7)),
                    ("else".into(), Operand::Imm(7)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    let program = optimize_program(program);
    let entry = &program.functions[0].blocks[0];

    assert!(entry.insts.is_empty());
    assert_eq!(
        entry.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(7))
        })
    );
}

#[test]
fn simplifies_phi_with_self_incoming_to_common_other_value() {
    let source = VirtualReg(1);
    let merged = VirtualReg(2);
    let mut program = program_with_blocks(vec![Block {
        label: "merge".into(),
        insts: vec![Inst::Phi {
            dst: merged,
            incoming: PhiIncoming::from([
                ("entry".into(), Operand::Reg(source)),
                ("backedge".into(), Operand::Reg(merged)),
            ]),
        }],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(merged)),
        }),
    }]);

    assert!(phi::simplify_phis(&mut program));
    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [Inst::Move { dst, src }] if *dst == merged && *src == source
    ));
}

#[test]
fn does_not_propagate_conflicting_phi_constants() {
    let cond = VirtualReg(1);
    let merged = VirtualReg(2);
    let program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        empty_jump("then", "merge"),
        empty_jump("else", "merge"),
        Block {
            label: "merge".into(),
            insts: vec![Inst::Phi {
                dst: merged,
                incoming: PhiIncoming::from([
                    ("then".into(), Operand::Imm(1)),
                    ("else".into(), Operand::Imm(2)),
                ]),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged)),
            }),
        },
    ]);

    let program = optimize_program(program);
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    assert!(matches!(merge.insts.as_slice(), [Inst::Phi { .. }]));
    assert_eq!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(merged))
        })
    );
}

#[test]
fn simplifies_constant_branches_and_removes_dead_side() {
    let cond = VirtualReg(1);
    let program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: vec![Inst::Load {
                dst: cond,
                src: LoadSource::Imm(0),
            }],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        ret("then", 1),
        ret("else", 2),
    ]);

    let program = optimize_program(program);

    assert_eq!(
        program.functions[0]
            .blocks
            .iter()
            .map(|block| block.label.as_str())
            .collect::<Vec<_>>(),
        vec!["entry"]
    );
    assert_eq!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(2))
        })
    );
}

#[test]
fn simplifies_branch_with_matching_targets() {
    let cond = VirtualReg(1);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "exit".into(),
                else_bb: "exit".into(),
            }),
        },
        ret("exit", 0),
    ]);
    program.functions[0].params.push(cond);

    let program = optimize_program(program);

    assert_eq!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Imm(0))
        })
    );
}

#[test]
fn folds_single_use_compare_into_branch_condition() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let cond = VirtualReg(3);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Lt,
                dst: cond,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        ret("then", 1),
        ret("else", 0),
    ]);
    program.functions[0].params.extend([lhs, rhs]);

    assert!(cleanup::fold_compare_branches(&mut program));

    assert!(program.functions[0].blocks[0].insts.is_empty());
    assert_eq!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Branch {
            cond: BranchCond::Compare {
                op: CompareOp::Lt,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
            then_bb: "then".into(),
            else_bb: "else".into(),
        })
    );
}

#[test]
fn keeps_compare_value_when_branch_result_has_other_uses() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let cond = VirtualReg(3);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Eq,
                dst: cond,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        Block {
            label: "then".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(cond)),
            }),
        },
        ret("else", 0),
    ]);
    program.functions[0].params.extend([lhs, rhs]);

    assert!(!cleanup::fold_compare_branches(&mut program));

    assert!(matches!(
        program.functions[0].blocks[0].terminator,
        Some(Terminator::Branch {
            cond: BranchCond::Truthy(Operand::Reg(reg)),
            ..
        }) if reg == cond
    ));
    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [Inst::Binary {
            op: BinaryOp::Eq,
            dst,
            ..
        }] if *dst == cond
    ));
}

#[test]
fn eliminates_common_binary_expression_in_same_block() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let first = VirtualReg(3);
    let second = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.extend([lhs, rhs]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [Inst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(binary_lhs),
            rhs: Operand::Reg(binary_rhs),
        }] if *dst == first && *binary_lhs == lhs && *binary_rhs == rhs
    ));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn eliminates_common_binary_expression_across_blocks() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let first = VirtualReg(3);
    let second = VirtualReg(4);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: first,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "next".into(),
            }),
        },
        Block {
            label: "next".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(second)),
            }),
        },
    ]);
    program.functions[0].params.extend([lhs, rhs]);

    let program = optimize_program(program);
    let entry = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "entry")
        .unwrap();

    assert!(matches!(
        entry.insts.as_slice(),
        [Inst::Binary { dst, .. }] if *dst == first
    ));
    assert_eq!(
        entry.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn eliminates_common_addr_of_expression() {
    let x = object(1, "x");
    let first = VirtualReg(1);
    let second = VirtualReg(2);
    let loaded = VirtualReg(3);
    let program = program_with_objects(
        vec![x.clone()],
        vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::AddrOf {
                    dst: first,
                    src: x.clone(),
                },
                Inst::AddrOf {
                    dst: second,
                    src: x,
                },
                Inst::Load {
                    dst: loaded,
                    src: LoadSource::Address(Address::Mem(Mem {
                        base: second,
                        offset: 0,
                    })),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loaded)),
            }),
        }],
    );

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [
            Inst::AddrOf { dst, .. },
            Inst::Load {
                src: LoadSource::Address(Address::Mem(Mem { base, offset: 0 })),
                ..
            },
        ] if *dst == first && *base == first
    ));
}

#[test]
fn eliminates_common_label_load_expression() {
    let first = VirtualReg(1);
    let second = VirtualReg(2);
    let loaded = VirtualReg(3);
    let program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Load {
                dst: first,
                src: LoadSource::Label("global".into()),
            },
            Inst::Load {
                dst: second,
                src: LoadSource::Label("global".into()),
            },
            Inst::Load {
                dst: loaded,
                src: LoadSource::Address(Address::Mem(Mem {
                    base: second,
                    offset: 0,
                })),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(loaded)),
        }),
    }]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [
            Inst::Load {
                dst,
                src: LoadSource::Label(label),
            },
            Inst::Load {
                src: LoadSource::Address(Address::Mem(Mem { base, offset: 0 })),
                ..
            },
        ] if *dst == first && label == "global" && *base == first
    ));
}

#[test]
fn eliminates_common_pure_call_expression() {
    let param = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let pure_function = Function {
        label: "pure".into(),
        params: vec![param],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "pure_entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(param)),
            }),
        }],
    };
    let main_function = Function {
        label: "main".into(),
        params: vec![param],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Call {
                    dst: Some(first),
                    callee: "pure".into(),
                    args: vec![Operand::Reg(param)],
                },
                Inst::Call {
                    dst: Some(second),
                    callee: "pure".into(),
                    args: vec![Operand::Reg(param)],
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(second)),
            }),
        }],
    };
    let mut program = program_with_functions(vec![pure_function, main_function]);

    assert!(super::cse::eliminate_common_expressions(&mut program));
    super::phi::simplify_phis(&mut program);
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let main = program
        .functions
        .iter()
        .find(|function| function.label == "main")
        .unwrap();

    assert!(matches!(
        main.blocks[0].insts.as_slice(),
        [Inst::Call { dst: Some(dst), callee, args }]
            if *dst == first && callee == "pure" && args.as_slice() == [Operand::Reg(param)]
    ));
    assert_eq!(
        main.blocks[0].terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn keeps_common_impure_call_expression() {
    let param = VirtualReg(1);
    let first = VirtualReg(2);
    let second = VirtualReg(3);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Call {
                dst: Some(first),
                callee: "observe".into(),
                args: vec![Operand::Reg(param)],
            },
            Inst::Call {
                dst: Some(second),
                callee: "observe".into(),
                args: vec![Operand::Reg(param)],
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.push(param);

    assert!(!super::cse::eliminate_common_expressions(&mut program));
    assert!(matches!(
        program.functions[0].blocks[0].insts.as_slice(),
        [
            Inst::Call { dst: Some(first_dst), callee: first_callee, .. },
            Inst::Call { dst: Some(second_dst), callee: second_callee, .. },
        ] if *first_dst == first
            && *second_dst == second
            && first_callee == "observe"
            && second_callee == "observe"
    ));
}

#[test]
fn keeps_pure_call_expression_with_different_args() {
    let pure_param = VirtualReg(1);
    let first_arg = VirtualReg(2);
    let second_arg = VirtualReg(3);
    let first = VirtualReg(4);
    let second = VirtualReg(5);
    let pure_function = Function {
        label: "pure".into(),
        params: vec![pure_param],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "pure_entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(pure_param)),
            }),
        }],
    };
    let main_function = Function {
        label: "main".into(),
        params: vec![first_arg, second_arg],
        objects: Vec::new(),
        blocks: vec![Block {
            label: "entry".into(),
            insts: vec![
                Inst::Call {
                    dst: Some(first),
                    callee: "pure".into(),
                    args: vec![Operand::Reg(first_arg)],
                },
                Inst::Call {
                    dst: Some(second),
                    callee: "pure".into(),
                    args: vec![Operand::Reg(second_arg)],
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(second)),
            }),
        }],
    };
    let mut program = program_with_functions(vec![pure_function, main_function]);

    assert!(!super::cse::eliminate_common_expressions(&mut program));
    assert!(matches!(
        program.functions[1].blocks[0].insts.as_slice(),
        [
            Inst::Call { dst: Some(first_dst), args: first_args, .. },
            Inst::Call { dst: Some(second_dst), args: second_args, .. },
        ] if *first_dst == first
            && *second_dst == second
            && first_args.as_slice() == [Operand::Reg(first_arg)]
            && second_args.as_slice() == [Operand::Reg(second_arg)]
    ));
}

#[test]
fn eliminates_value_numbered_expression_in_one_cse_pass() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let extra = VirtualReg(3);
    let first_sum = VirtualReg(4);
    let first_use = VirtualReg(5);
    let second_sum = VirtualReg(6);
    let second_use = VirtualReg(7);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first_use,
                lhs: Operand::Reg(first_sum),
                rhs: Operand::Reg(extra),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second_sum,
                lhs: Operand::Reg(rhs),
                rhs: Operand::Reg(lhs),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second_use,
                lhs: Operand::Reg(second_sum),
                rhs: Operand::Reg(extra),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second_use)),
        }),
    }]);
    program.functions[0].params.extend([lhs, rhs, extra]);

    assert!(super::cse::eliminate_common_expressions(&mut program));
    super::phi::simplify_phis(&mut program);
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [
            Inst::Binary { dst: sum_dst, .. },
            Inst::Binary { dst: use_dst, .. },
        ] if *sum_dst == first_sum && *use_dst == first_use
    ));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first_use))
        })
    );
}

#[test]
fn uses_phi_as_value_leader_for_merge_expression() {
    let cond = VirtualReg(1);
    let lhs = VirtualReg(2);
    let rhs = VirtualReg(3);
    let then_sum = VirtualReg(4);
    let else_sum = VirtualReg(5);
    let phi_sum = VirtualReg(6);
    let merged_sum = VirtualReg(7);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        Block {
            label: "then".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: then_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "else".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: else_sum,
                lhs: Operand::Reg(rhs),
                rhs: Operand::Reg(lhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "merge".into(),
            insts: vec![
                Inst::Phi {
                    dst: phi_sum,
                    incoming: PhiIncoming::from([
                        ("then".into(), Operand::Reg(then_sum)),
                        ("else".into(), Operand::Reg(else_sum)),
                    ]),
                },
                Inst::Binary {
                    op: BinaryOp::Add,
                    dst: merged_sum,
                    lhs: Operand::Reg(lhs),
                    rhs: Operand::Reg(rhs),
                },
            ],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged_sum)),
            }),
        },
    ]);
    program.functions[0].params.extend([cond, lhs, rhs]);

    assert!(super::cse::eliminate_common_expressions(&mut program));
    super::phi::simplify_phis(&mut program);
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    assert!(matches!(
        merge.insts.as_slice(),
        [Inst::Phi { dst, .. }] if *dst == phi_sum
    ));
    assert_eq!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(phi_sum))
        })
    );
}

#[test]
fn inserts_phi_when_predecessor_leaders_differ() {
    let cond = VirtualReg(1);
    let lhs = VirtualReg(2);
    let rhs = VirtualReg(3);
    let then_sum = VirtualReg(4);
    let else_sum = VirtualReg(5);
    let merged_sum = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        Block {
            label: "then".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: then_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "else".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: else_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "merge".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: merged_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged_sum)),
            }),
        },
    ]);
    program.functions[0].params.extend([cond, lhs, rhs]);

    assert!(super::cse::eliminate_common_expressions(&mut program));
    super::phi::simplify_phis(&mut program);
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();

    let [Inst::Phi { dst, incoming }] = merge.insts.as_slice() else {
        panic!("expected PRE phi");
    };
    assert_eq!(incoming.get("then"), Some(&Operand::Reg(then_sum)));
    assert_eq!(incoming.get("else"), Some(&Operand::Reg(else_sum)));
    assert_eq!(
        merge.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(*dst))
        })
    );
}

#[test]
fn inserts_phi_when_later_successor_needs_merge_value() {
    let cond = VirtualReg(1);
    let lhs = VirtualReg(2);
    let rhs = VirtualReg(3);
    let then_sum = VirtualReg(4);
    let else_sum = VirtualReg(5);
    let merged_sum = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "then".into(),
                else_bb: "else".into(),
            }),
        },
        Block {
            label: "then".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: then_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "else".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: else_sum,
                lhs: Operand::Reg(rhs),
                rhs: Operand::Reg(lhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        empty_jump("merge", "use"),
        Block {
            label: "use".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: merged_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged_sum)),
            }),
        },
    ]);
    program.functions[0].params.extend([cond, lhs, rhs]);

    assert!(super::cse::eliminate_common_expressions(&mut program));
    super::phi::simplify_phis(&mut program);
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let merge = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "merge")
        .unwrap();
    let [Inst::Phi { dst, incoming }] = merge.insts.as_slice() else {
        panic!("expected PRE phi in merge block");
    };
    assert_eq!(incoming.get("then"), Some(&Operand::Reg(then_sum)));
    assert_eq!(incoming.get("else"), Some(&Operand::Reg(else_sum)));

    let use_block = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "use")
        .unwrap();
    assert!(use_block.insts.is_empty());
    assert_eq!(
        use_block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(*dst))
        })
    );
}

#[test]
fn does_not_insert_pre_phi_for_register_copy_value() {
    let cond = VirtualReg(1);
    let original = VirtualReg(25);
    let loop_value = VirtualReg(26);
    let body_copy = VirtualReg(27);
    let mut program = program_with_blocks(vec![
        empty_jump("entry", "loop"),
        Block {
            label: "loop".into(),
            insts: vec![Inst::Move {
                dst: loop_value,
                src: original,
            }],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "body".into(),
                else_bb: "exit".into(),
            }),
        },
        Block {
            label: "body".into(),
            insts: vec![Inst::Move {
                dst: body_copy,
                src: loop_value,
            }],
            terminator: Some(Terminator::Jump {
                target: "loop".into(),
            }),
        },
        Block {
            label: "exit".into(),
            insts: Vec::new(),
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(loop_value)),
            }),
        },
    ]);
    program.functions[0].params.extend([cond, original]);

    assert!(!super::cse::eliminate_common_expressions(&mut program));
    assert!(super::copyprop::propagate_register_copies(&mut program));
    let loop_block = program.functions[0]
        .blocks
        .iter()
        .find(|block| block.label == "loop")
        .unwrap();
    assert!(
        !loop_block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Phi { .. }))
    );
}

#[test]
fn splits_conditional_edge_after_pre_phi_insertion() {
    let cond = VirtualReg(1);
    let lhs = VirtualReg(2);
    let rhs = VirtualReg(3);
    let entry_sum = VirtualReg(4);
    let else_sum = VirtualReg(5);
    let merged_sum = VirtualReg(6);
    let mut program = program_with_blocks(vec![
        Block {
            label: "entry".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: entry_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Branch {
                cond: BranchCond::Truthy(Operand::Reg(cond)),
                then_bb: "merge".into(),
                else_bb: "else".into(),
            }),
        },
        Block {
            label: "else".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: else_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Jump {
                target: "merge".into(),
            }),
        },
        Block {
            label: "merge".into(),
            insts: vec![Inst::Binary {
                op: BinaryOp::Add,
                dst: merged_sum,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            }],
            terminator: Some(Terminator::Ret {
                value: Some(Operand::Reg(merged_sum)),
            }),
        },
    ]);
    program.functions[0].params.extend([cond, lhs, rhs]);

    let program = optimize_program(program);
    assert!(!program.functions[0].blocks.iter().any(|block| {
        block
            .insts
            .iter()
            .any(|inst| matches!(inst, Inst::Binary { dst, .. } if *dst == merged_sum))
    }));
    for block in &program.functions[0].blocks {
        for inst in &block.insts {
            let Inst::Phi { incoming, .. } = inst else {
                continue;
            };
            for predecessor in incoming.keys() {
                let predecessor = program.functions[0]
                    .blocks
                    .iter()
                    .find(|block| block.label == *predecessor)
                    .unwrap();
                assert!(!matches!(
                    predecessor.terminator,
                    Some(Terminator::Branch { .. })
                ));
            }
        }
    }
}

#[test]
fn eliminates_commutative_binary_expression_with_reversed_operands() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let first = VirtualReg(3);
    let second = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Add,
                dst: first,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
            Inst::Binary {
                op: BinaryOp::Add,
                dst: second,
                lhs: Operand::Reg(rhs),
                rhs: Operand::Reg(lhs),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.extend([lhs, rhs]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [Inst::Binary { dst, .. }] if *dst == first
    ));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(first))
        })
    );
}

#[test]
fn keeps_non_commutative_binary_expression_with_reversed_operands() {
    let lhs = VirtualReg(1);
    let rhs = VirtualReg(2);
    let first = VirtualReg(3);
    let second = VirtualReg(4);
    let mut program = program_with_blocks(vec![Block {
        label: "entry".into(),
        insts: vec![
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: first,
                lhs: Operand::Reg(lhs),
                rhs: Operand::Reg(rhs),
            },
            Inst::Binary {
                op: BinaryOp::Sub,
                dst: second,
                lhs: Operand::Reg(rhs),
                rhs: Operand::Reg(lhs),
            },
        ],
        terminator: Some(Terminator::Ret {
            value: Some(Operand::Reg(second)),
        }),
    }]);
    program.functions[0].params.extend([lhs, rhs]);

    let program = optimize_program(program);
    let block = &program.functions[0].blocks[0];

    assert!(matches!(
        block.insts.as_slice(),
        [Inst::Binary {
            op: BinaryOp::Sub,
            dst,
            lhs: Operand::Reg(binary_lhs),
            rhs: Operand::Reg(binary_rhs),
        }] if *dst == second && *binary_lhs == rhs && *binary_rhs == lhs
    ));
    assert_eq!(
        block.terminator,
        Some(Terminator::Ret {
            value: Some(Operand::Reg(second))
        })
    );
}
