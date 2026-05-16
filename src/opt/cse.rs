use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, Block, BlockPosition, BlockState, BranchCond, DataflowAnalysis, Function,
    Inst, InstPosition, LoadSource, Object, Operand, Program, Terminator, VirtualReg,
    analyze_dataflow,
};

pub(super) fn eliminate_common_expressions(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;
    for function in &mut program.functions {
        let mut analysis = CseAnalysis {
            pure_functions: &pure_functions,
            values: ValueInterner::default(),
        };
        let dataflow = analyze_dataflow(function, &mut analysis)
            .expect("common subexpression elimination requires a valid CFG");
        let mut replacements = HashMap::new();

        for (block_index, block) in function.blocks.iter_mut().enumerate() {
            let old_insts = std::mem::take(&mut block.insts);
            let mut new_insts = Vec::with_capacity(old_insts.len());

            for (inst_index, inst) in old_insts.into_iter().enumerate() {
                let replacement = dataflow
                    .insts
                    .get(&InstPosition(block_index, inst_index))
                    .and_then(|state| {
                        replacement_value(&inst, state, &pure_functions, &mut analysis.values)
                            .and_then(|(dst, value)| {
                                let leader =
                                    canonical_reg(*state.value_leaders.get(&value)?, &replacements);
                                (leader != dst).then_some((dst, leader))
                            })
                    });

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
            for block in &mut function.blocks {
                for inst in &mut block.insts {
                    replace_inst_uses(inst, &replacements);
                }
                if let Some(terminator) = &mut block.terminator {
                    replace_terminator_uses(terminator, &replacements);
                }
            }
        }
    }
    changed
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ValueKey {
    Reg(VirtualReg),
    Imm(i32),
    Label(String),
    AddrOf(Object),
    Binary {
        op: BinaryOp,
        lhs: ValueId,
        rhs: ValueId,
    },
    Call {
        callee: String,
        args: Vec<ValueId>,
    },
}

type ValueId = usize;

#[derive(Clone, Debug, Default)]
struct ValueInterner {
    values: Vec<ValueKey>,
    ids: HashMap<ValueKey, ValueId>,
}

impl ValueInterner {
    fn intern(&mut self, value: ValueKey) -> ValueId {
        if let Some(id) = self.ids.get(&value) {
            return *id;
        }

        let id = self.values.len();
        self.values.push(value.clone());
        self.ids.insert(value, id);
        id
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CseState {
    reg_values: HashMap<VirtualReg, ValueId>,
    value_leaders: HashMap<ValueId, VirtualReg>,
}

struct CseAnalysis<'a> {
    pure_functions: &'a HashSet<String>,
    values: ValueInterner,
}

impl DataflowAnalysis for CseAnalysis<'_> {
    type State = CseState;
    type Inst = CseState;

    fn entry_state(&mut self, function: &Function) -> Self::State {
        let mut state = CseState::default();
        for param in &function.params {
            let value = self.values.intern(ValueKey::Reg(*param));
            define_reg_value(&mut state, *param, value);
        }
        state
    }

    fn predecessor_state(
        &mut self,
        function: &Function,
        block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        let predecessor_label = &function.blocks[predecessor.0].label;
        let predecessor_output = &blocks[&predecessor].output;
        let mut state = predecessor_output.clone();

        for inst in &function.blocks[block.0].insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };
            let value = incoming
                .get(predecessor_label)
                .map(|value| operand_value(value, predecessor_output, &mut self.values))
                .unwrap_or_else(|| self.values.intern(ValueKey::Reg(*dst)));
            state.reg_values.insert(*dst, value);
        }

        state
    }

    fn merge_predecessors(
        &mut self,
        _block: &Block,
        predecessors: Vec<Self::State>,
    ) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| merge_cse_states(&lhs, &rhs, &mut self.values))
            .unwrap_or_default()
    }

    fn analyze_block(
        &mut self,
        block: &Block,
        input: Self::State,
        _output: Self::State,
    ) -> (BlockState<Self::State>, Vec<Self::Inst>) {
        let mut available = input.clone();
        let mut insts = Vec::with_capacity(block.insts.len());

        for inst in &block.insts {
            insts.push(available.clone());
            transfer_cse_inst(inst, &mut available, self.pure_functions, &mut self.values);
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

fn merge_cse_states(lhs: &CseState, rhs: &CseState, values: &mut ValueInterner) -> CseState {
    let regs = lhs
        .reg_values
        .keys()
        .chain(rhs.reg_values.keys())
        .copied()
        .collect::<std::collections::HashSet<_>>();

    let reg_values = regs
        .into_iter()
        .filter_map(|reg| {
            let lhs_value = reg_value(lhs, reg, values);
            let rhs_value = reg_value(rhs, reg, values);
            (lhs_value == rhs_value).then_some((reg, lhs_value))
        })
        .collect();

    let value_leaders = lhs
        .value_leaders
        .iter()
        .filter_map(|(value, lhs_reg)| {
            rhs.value_leaders
                .get(value)
                .filter(|rhs_reg| *rhs_reg == lhs_reg)
                .map(|_| (*value, *lhs_reg))
        })
        .collect();

    CseState {
        reg_values,
        value_leaders,
    }
}

fn transfer_cse_inst(
    inst: &Inst,
    state: &mut CseState,
    pure_functions: &HashSet<String>,
    values: &mut ValueInterner,
) {
    if let Some((dst, value)) = inst_value(inst, state, pure_functions, values) {
        define_reg_value(state, dst, value);
    }
}

impl ValueKey {
    fn binary(op: BinaryOp, lhs: ValueId, rhs: ValueId) -> Self {
        let (lhs, rhs) = normalize_value_operands(op, lhs, rhs);
        Self::Binary { op, lhs, rhs }
    }

    fn call(
        callee: String,
        args: &[Operand],
        state: &CseState,
        values: &mut ValueInterner,
    ) -> Self {
        Self::Call {
            callee,
            args: args
                .iter()
                .map(|arg| operand_value(arg, state, values))
                .collect(),
        }
    }
}

fn inst_value(
    inst: &Inst,
    state: &CseState,
    pure_functions: &HashSet<String>,
    values: &mut ValueInterner,
) -> Option<(VirtualReg, ValueId)> {
    match inst {
        Inst::Phi { dst, .. } => Some((*dst, reg_value(state, *dst, values))),
        Inst::Move { dst, src } => Some((*dst, reg_value(state, *src, values))),
        Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        } => Some((*dst, values.intern(ValueKey::Imm(*value)))),
        Inst::Load {
            dst,
            src: LoadSource::Label(label),
        } => Some((*dst, values.intern(ValueKey::Label(label.clone())))),
        Inst::Load { dst, .. } => Some((*dst, values.intern(ValueKey::Reg(*dst)))),
        Inst::Call {
            dst: Some(dst),
            callee,
            args,
        } if pure_functions.contains(callee) => {
            let value = ValueKey::call(callee.clone(), args, state, values);
            Some((*dst, values.intern(value)))
        }
        Inst::Call { dst: Some(dst), .. } => Some((*dst, values.intern(ValueKey::Reg(*dst)))),
        Inst::AddrOf { dst, src } => Some((*dst, values.intern(ValueKey::AddrOf(src.clone())))),
        Inst::Binary { op, dst, lhs, rhs } => {
            let value = ValueKey::binary(
                *op,
                operand_value(lhs, state, values),
                operand_value(rhs, state, values),
            );
            Some((*dst, values.intern(value)))
        }
        Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { dst: None, .. } => None,
    }
}

fn replacement_value(
    inst: &Inst,
    state: &CseState,
    pure_functions: &HashSet<String>,
    values: &mut ValueInterner,
) -> Option<(VirtualReg, ValueId)> {
    match inst {
        Inst::Phi { dst, .. } => state
            .reg_values
            .get(dst)
            .copied()
            .map(|value| (*dst, value)),
        Inst::Move { dst, src } => Some((*dst, reg_value(state, *src, values))),
        Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        } => Some((*dst, values.intern(ValueKey::Imm(*value)))),
        Inst::Load {
            dst,
            src: LoadSource::Label(label),
        } => Some((*dst, values.intern(ValueKey::Label(label.clone())))),
        Inst::AddrOf { dst, src } => Some((*dst, values.intern(ValueKey::AddrOf(src.clone())))),
        Inst::Binary { op, dst, lhs, rhs } => {
            let value = ValueKey::binary(
                *op,
                operand_value(lhs, state, values),
                operand_value(rhs, state, values),
            );
            Some((*dst, values.intern(value)))
        }
        Inst::Call {
            dst: Some(dst),
            callee,
            args,
        } if pure_functions.contains(callee) => {
            let value = ValueKey::call(callee.clone(), args, state, values);
            Some((*dst, values.intern(value)))
        }
        Inst::Load { .. } | Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. } => None,
    }
}

fn define_reg_value(state: &mut CseState, reg: VirtualReg, value: ValueId) {
    state.reg_values.insert(reg, value);
    state.value_leaders.entry(value).or_insert(reg);
}

fn reg_value(state: &CseState, reg: VirtualReg, values: &mut ValueInterner) -> ValueId {
    state
        .reg_values
        .get(&reg)
        .copied()
        .unwrap_or_else(|| values.intern(ValueKey::Reg(reg)))
}

fn operand_value(operand: &Operand, state: &CseState, values: &mut ValueInterner) -> ValueId {
    match operand {
        Operand::Imm(value) => values.intern(ValueKey::Imm(*value)),
        Operand::Reg(reg) => reg_value(state, *reg, values),
    }
}

fn normalize_value_operands(
    op: BinaryOp,
    mut lhs: ValueId,
    mut rhs: ValueId,
) -> (ValueId, ValueId) {
    if is_commutative(op) && rhs < lhs {
        std::mem::swap(&mut lhs, &mut rhs);
    }
    (lhs, rhs)
}

fn is_commutative(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::Add
            | BinaryOp::Mul
            | BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Xor
            | BinaryOp::Eq
            | BinaryOp::NotEq
    )
}

fn replace_inst_uses(inst: &mut Inst, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match inst {
        Inst::Phi { incoming, .. } => {
            for value in incoming.values_mut() {
                replace_operand(value, replacements);
            }
        }
        Inst::Move { src, .. } => *src = canonical_reg(*src, replacements),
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
        Terminator::Branch { cond, .. } => replace_branch_cond(cond, replacements),
        Terminator::Jump { .. } => {}
        Terminator::Ret { value } => {
            if let Some(value) = value {
                replace_operand(value, replacements);
            }
        }
    }
}

fn replace_branch_cond(cond: &mut BranchCond, replacements: &HashMap<VirtualReg, VirtualReg>) {
    match cond {
        BranchCond::Truthy(cond) => replace_operand(cond, replacements),
        BranchCond::Compare { lhs, rhs, .. } => {
            replace_operand(lhs, replacements);
            replace_operand(rhs, replacements);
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
