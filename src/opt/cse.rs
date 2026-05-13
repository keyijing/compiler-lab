use std::collections::HashMap;

use crate::ir::{
    Address, BinaryOp, Block, BlockPosition, BlockState, DataflowAnalysis, Function, Inst,
    InstPosition, LoadSource, Object, Operand, Program, Terminator, VirtualReg, analyze_dataflow,
};

pub(super) fn eliminate_common_expressions(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let dataflow = analyze_dataflow(function, CseAnalysis)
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
                        replacement_value(&inst, state).and_then(|(dst, value)| {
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
        lhs: Box<ValueKey>,
        rhs: Box<ValueKey>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CseState {
    reg_values: HashMap<VirtualReg, ValueKey>,
    value_leaders: HashMap<ValueKey, VirtualReg>,
}

struct CseAnalysis;

impl DataflowAnalysis for CseAnalysis {
    type State = CseState;
    type Inst = CseState;

    fn entry_state(&self, function: &Function) -> Self::State {
        let mut state = CseState::default();
        for param in &function.params {
            define_reg_value(&mut state, *param, ValueKey::Reg(*param));
        }
        state
    }

    fn predecessor_state(
        &self,
        function: &Function,
        block: BlockPosition,
        predecessor: BlockPosition,
        blocks: &HashMap<BlockPosition, BlockState<Self::State>>,
    ) -> Self::State {
        phi_edge_values(
            &function.blocks[block.0].insts,
            &function.blocks[predecessor.0].label,
            &blocks[&predecessor].output,
        )
    }

    fn merge_predecessors(&self, _block: &Block, predecessors: Vec<Self::State>) -> Self::State {
        predecessors
            .into_iter()
            .reduce(|lhs, rhs| merge_cse_states(&lhs, &rhs))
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

fn merge_cse_states(lhs: &CseState, rhs: &CseState) -> CseState {
    let regs = lhs
        .reg_values
        .keys()
        .chain(rhs.reg_values.keys())
        .copied()
        .collect::<std::collections::HashSet<_>>();

    let reg_values = regs
        .into_iter()
        .filter_map(|reg| {
            let lhs_value = reg_value(lhs, reg);
            let rhs_value = reg_value(rhs, reg);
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
                .map(|_| (value.clone(), *lhs_reg))
        })
        .collect();

    CseState {
        reg_values,
        value_leaders,
    }
}

fn transfer_cse_inst(inst: &Inst, state: &mut CseState) {
    if let Some((dst, value)) = inst_value(inst, state) {
        define_reg_value(state, dst, value);
    }
}

impl ValueKey {
    fn binary(op: BinaryOp, lhs: ValueKey, rhs: ValueKey) -> Self {
        let (lhs, rhs) = normalize_value_operands(op, lhs, rhs);
        Self::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }
    }
}

fn inst_value(inst: &Inst, state: &CseState) -> Option<(VirtualReg, ValueKey)> {
    match inst {
        Inst::Phi { dst, .. } => Some((*dst, reg_value(state, *dst))),
        Inst::Move { dst, src } => Some((*dst, reg_value(state, *src))),
        Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        } => Some((*dst, ValueKey::Imm(*value))),
        Inst::Load {
            dst,
            src: LoadSource::Label(label),
        } => Some((*dst, ValueKey::Label(label.clone()))),
        Inst::Load { dst, .. } | Inst::Call { dst: Some(dst), .. } => {
            Some((*dst, ValueKey::Reg(*dst)))
        }
        Inst::AddrOf { dst, src } => Some((*dst, ValueKey::AddrOf(src.clone()))),
        Inst::Binary { op, dst, lhs, rhs } => Some((
            *dst,
            ValueKey::binary(*op, operand_value(lhs, state), operand_value(rhs, state)),
        )),
        Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { dst: None, .. } => None,
    }
}

fn replacement_value(inst: &Inst, state: &CseState) -> Option<(VirtualReg, ValueKey)> {
    match inst {
        Inst::Phi { dst, .. } => state
            .reg_values
            .get(dst)
            .cloned()
            .map(|value| (*dst, value)),
        Inst::Move { dst, src } => Some((*dst, reg_value(state, *src))),
        Inst::Load {
            dst,
            src: LoadSource::Imm(value),
        } => Some((*dst, ValueKey::Imm(*value))),
        Inst::Load {
            dst,
            src: LoadSource::Label(label),
        } => Some((*dst, ValueKey::Label(label.clone()))),
        Inst::AddrOf { dst, src } => Some((*dst, ValueKey::AddrOf(src.clone()))),
        Inst::Binary { op, dst, lhs, rhs } => Some((
            *dst,
            ValueKey::binary(*op, operand_value(lhs, state), operand_value(rhs, state)),
        )),
        Inst::Load { .. } | Inst::Store { .. } | Inst::Zero { .. } | Inst::Call { .. } => None,
    }
}

fn define_reg_value(state: &mut CseState, reg: VirtualReg, value: ValueKey) {
    state.reg_values.insert(reg, value.clone());
    state.value_leaders.entry(value).or_insert(reg);
}

fn reg_value(state: &CseState, reg: VirtualReg) -> ValueKey {
    state
        .reg_values
        .get(&reg)
        .cloned()
        .unwrap_or(ValueKey::Reg(reg))
}

fn operand_value(operand: &Operand, state: &CseState) -> ValueKey {
    match operand {
        Operand::Imm(value) => ValueKey::Imm(*value),
        Operand::Reg(reg) => reg_value(state, *reg),
    }
}

fn phi_edge_values(
    successor_insts: &[Inst],
    predecessor_label: &str,
    predecessor_output: &CseState,
) -> CseState {
    let mut state = predecessor_output.clone();

    for inst in successor_insts {
        let Inst::Phi { dst, incoming } = inst else {
            continue;
        };
        let value = incoming
            .iter()
            .find(|incoming| incoming.pred == predecessor_label)
            .map(|incoming| operand_value(&incoming.value, predecessor_output))
            .unwrap_or(ValueKey::Reg(*dst));
        state.reg_values.insert(*dst, value);
    }

    state
}

fn normalize_value_operands(
    op: BinaryOp,
    mut lhs: ValueKey,
    mut rhs: ValueKey,
) -> (ValueKey, ValueKey) {
    if is_commutative(op) && value_sort_key(&rhs) < value_sort_key(&lhs) {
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

fn value_sort_key(value: &ValueKey) -> String {
    match value {
        ValueKey::Reg(reg) => format!("r{:010}", reg.index()),
        ValueKey::Imm(value) => format!("i{value:+011}"),
        ValueKey::Label(label) => format!("l{label}"),
        ValueKey::AddrOf(object) => format!("a{:010}", object.id),
        ValueKey::Binary { op, lhs, rhs } => {
            format!("b{op:?}({},{})", value_sort_key(lhs), value_sort_key(rhs))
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
