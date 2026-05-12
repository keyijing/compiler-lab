use std::collections::HashMap;

use crate::ir::{
    Address, BinaryOp, Block, BlockState, DataflowAnalysis, Function, FunctionState, Inst,
    InstPosition, LoadSource, Object, Operand, Program, Terminator, VirtualReg, analyze_dataflow,
};

pub(super) fn eliminate_common_expressions(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let dataflow = analyze_dataflow(function, CseAnalysis)
            .expect("common subexpression elimination requires a valid CFG");
        changed |= eliminate_function_common_expressions(function, &dataflow);
    }
    changed
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ExprKey {
    AddrOf(Object),
    Binary {
        op: BinaryOp,
        lhs: Operand,
        rhs: Operand,
    },
}

type CseState = HashMap<ExprKey, VirtualReg>;
type CseDataflow = FunctionState<CseState, CseState>;

struct CseAnalysis;

impl DataflowAnalysis for CseAnalysis {
    type State = CseState;
    type Inst = CseState;

    fn merge_predecessors(&self, _block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| merge_available_exprs(&lhs, &rhs))
            .unwrap_or_default()
    }

    fn analyze_block(
        &self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut available = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            insts.push(available.clone());
            transfer_cse_inst(inst, &mut available);
        }

        (
            BlockState {
                input,
                output: available,
            },
            insts,
        )
    }
}

fn merge_available_exprs(lhs: &CseState, rhs: &CseState) -> CseState {
    lhs.iter()
        .filter_map(|(expr, lhs_reg)| {
            rhs.get(expr)
                .filter(|rhs_reg| *rhs_reg == lhs_reg)
                .map(|_| (expr.clone(), *lhs_reg))
        })
        .collect()
}

fn transfer_cse_inst(inst: &Inst, state: &mut CseState) {
    if let Some((dst, expr)) = inst_expr(inst) {
        state.insert(expr, dst);
    }
}

impl ExprKey {
    fn binary(op: BinaryOp, lhs: Operand, rhs: Operand) -> Self {
        let (lhs, rhs) = op.normalize_operands(lhs, rhs);
        Self::Binary { op, lhs, rhs }
    }
}

fn inst_expr(inst: &Inst) -> Option<(VirtualReg, ExprKey)> {
    match inst {
        Inst::AddrOf { dst, src } => Some((*dst, ExprKey::AddrOf(src.clone()))),
        Inst::Binary { op, dst, lhs, rhs } => {
            Some((*dst, ExprKey::binary(*op, lhs.clone(), rhs.clone())))
        }
        Inst::Phi { .. }
        | Inst::Load { .. }
        | Inst::Store { .. }
        | Inst::Zero { .. }
        | Inst::Call { .. } => None,
    }
}

fn eliminate_function_common_expressions(function: &mut Function, dataflow: &CseDataflow) -> bool {
    let mut changed = false;
    let mut replacements = HashMap::new();

    for (block_index, block) in function.blocks.iter_mut().enumerate() {
        let old_insts = std::mem::take(&mut block.insts);
        let mut new_insts = Vec::with_capacity(old_insts.len());

        for (inst_index, inst) in old_insts.into_iter().enumerate() {
            let replacement = common_expression_replacement(
                &inst,
                dataflow
                    .insts
                    .get(&InstPosition(block_index, inst_index))
                    .unwrap_or(&CseState::default()),
                &replacements,
            );

            if let Some((dst, leader)) = replacement {
                replacements.insert(dst, leader);
                changed = true;
            } else {
                new_insts.push(inst);
            }
        }

        block.insts = new_insts;
    }

    if !replacements.is_empty() {
        replace_function_uses(function, &replacements);
    }

    changed
}

fn common_expression_replacement(
    inst: &Inst,
    state: &CseState,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) -> Option<(VirtualReg, VirtualReg)> {
    let (dst, key) = inst_expr(inst)?;
    let leader = canonical_reg(*state.get(&key)?, replacements);
    (leader != dst).then_some((dst, leader))
}

fn replace_function_uses(function: &mut Function, replacements: &HashMap<VirtualReg, VirtualReg>) {
    for block in &mut function.blocks {
        for inst in &mut block.insts {
            replace_inst_uses(inst, replacements);
        }
        if let Some(terminator) = &mut block.terminator {
            replace_terminator_uses(terminator, replacements);
        }
    }
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for incoming in incoming {
                replace_operand(&mut incoming.value, replacements);
            }
        }
        Inst::Load {
            src: LoadSource::Address(address),
            ..
        } => replace_address(address, replacements),
        Inst::Load { .. } => {}
        Inst::AddrOf { .. } => {}
        Inst::Store { dst, src } => {
            replace_address(dst, replacements);
            replace_operand(src, replacements);
        }
        Inst::Zero { dst, .. } => replace_address(dst, replacements),
        Inst::Binary { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
        }
        Inst::Call { args, .. } => {
            for arg in args {
                replace_operand(arg, replacements);
            }
        }
    }
}

fn replace_address(address: &mut Address, replacements: &HashMap<VirtualReg, VirtualReg>) {
    if let Address::Mem(mem) = address {
        mem.base = canonical_reg(mem.base, replacements);
    }
}

fn replace_terminator_uses(
    terminator: &mut Terminator,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) {
    match terminator {
        Terminator::Branch { cond, .. } => replace_operand(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_operand(operand: &mut Operand, replacements: &HashMap<VirtualReg, VirtualReg>) {
    let Operand::Reg(reg) = operand else {
        return;
    };
    let replacement = canonical_reg(*reg, replacements);
    if replacement != *reg {
        *operand = Operand::Reg(replacement);
    }
}

fn canonical_reg(
    mut reg: VirtualReg,
    replacements: &HashMap<VirtualReg, VirtualReg>,
) -> VirtualReg {
    while let Some(replacement) = replacements.get(&reg) {
        if *replacement == reg {
            break;
        }
        reg = *replacement;
    }
    reg
}
