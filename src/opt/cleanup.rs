use std::collections::{HashMap, HashSet};

use crate::ir::{
    Address, BinaryOp, Block, BranchCond, CompareOp, Function, Inst, LoadSource, Object, Operand,
    Program, Terminator, VirtualReg,
};

pub(super) fn remove_unreachable_blocks(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        if function.blocks.is_empty() {
            continue;
        }

        let reachable = reachable_block_labels(function);
        if reachable.len() == function.blocks.len() {
            continue;
        }

        changed = true;
        function
            .blocks
            .retain(|block| reachable.contains(&block.label));
        for block in &mut function.blocks {
            for inst in &mut block.insts {
                let Inst::Phi { incoming, .. } = inst else {
                    continue;
                };
                incoming.retain(|pred, _| reachable.contains(pred));
            }
        }
    }
    changed
}

fn reachable_block_labels(function: &Function) -> HashSet<String> {
    let mut reachable = HashSet::new();
    let mut worklist = vec![function.blocks[0].label.clone()];

    while let Some(label) = worklist.pop() {
        if !reachable.insert(label.clone()) {
            continue;
        }
        let Some(block) = function.blocks.iter().find(|block| block.label == label) else {
            continue;
        };
        worklist.extend(
            block
                .successor_labels()
                .into_iter()
                .map(ToString::to_string),
        );
    }

    reachable
}

pub(super) fn remove_empty_blocks(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        loop {
            let Some(candidate_index) =
                (1..function.blocks.len()).find(|index| can_remove(function, *index))
            else {
                break;
            };

            let candidate_label = function.blocks[candidate_index].label.clone();
            let target = match function.blocks[candidate_index].terminator.as_ref() {
                Some(Terminator::Jump { target }) => target.clone(),
                _ => unreachable!(),
            };
            let predecessors = predecessors_of(function, &candidate_label);

            for block in &mut function.blocks {
                if let Some(terminator) = &mut block.terminator {
                    terminator.replace_successor(&candidate_label, &target);
                }
            }

            if let Some(predecessor) = predecessors.first() {
                rewrite_phi_predecessor(function, &target, &candidate_label, predecessor);
            }

            function.blocks.remove(candidate_index);
            changed = true;
        }
    }
    changed
}

fn can_remove(function: &Function, block_index: usize) -> bool {
    let block = &function.blocks[block_index];
    if !block.insts.is_empty() {
        return false;
    }

    let Some(Terminator::Jump { target }) = &block.terminator else {
        return false;
    };
    if target == &block.label {
        return false;
    }

    let Some(target_block) = function
        .blocks
        .iter()
        .find(|candidate| candidate.label == *target)
    else {
        return false;
    };
    let predecessors = predecessors_of(function, &block.label);
    if predecessors.is_empty() {
        return false;
    }

    if !target_block
        .insts
        .iter()
        .any(|inst| matches!(inst, Inst::Phi { .. }))
    {
        return true;
    }
    if predecessors.len() != 1 {
        return false;
    }
    let Some(predecessor_block) = function
        .blocks
        .iter()
        .find(|candidate| candidate.label == predecessors[0])
    else {
        return false;
    };
    if matches!(
        predecessor_block.terminator,
        Some(Terminator::Branch { .. })
    ) {
        return false;
    }
    !target_block.insts.iter().any(|inst| {
        let Inst::Phi { incoming, .. } = inst else {
            return false;
        };
        incoming.contains_key(&predecessors[0])
    })
}

pub(super) fn simplify_trivial_branches(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        for block in &mut function.blocks {
            let Some(Terminator::Branch {
                then_bb, else_bb, ..
            }) = &block.terminator
            else {
                continue;
            };
            if then_bb != else_bb {
                continue;
            }
            block.terminator = Some(Terminator::Jump {
                target: then_bb.clone(),
            });
            changed = true;
        }
    }
    changed
}

pub(super) fn merge_linear_blocks(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        loop {
            let Some((predecessor_index, target_index)) = find_linear_merge_candidate(function)
            else {
                break;
            };

            merge_linear_block(function, predecessor_index, target_index);
            changed = true;
        }
    }
    changed
}

fn find_linear_merge_candidate(function: &Function) -> Option<(usize, usize)> {
    (0..function.blocks.len()).find_map(|predecessor_index| {
        let predecessor = &function.blocks[predecessor_index];
        let Some(Terminator::Jump { target }) = &predecessor.terminator else {
            return None;
        };
        let target_index = function
            .blocks
            .iter()
            .position(|block| block.label == *target)?;
        can_merge_linear_block(function, predecessor_index, target_index)
            .then_some((predecessor_index, target_index))
    })
}

fn can_merge_linear_block(
    function: &Function,
    predecessor_index: usize,
    target_index: usize,
) -> bool {
    if target_index == 0 || predecessor_index == target_index {
        return false;
    }

    let predecessor = &function.blocks[predecessor_index];
    let target = &function.blocks[target_index];
    if target
        .insts
        .iter()
        .any(|inst| matches!(inst, Inst::Phi { .. }))
    {
        return false;
    }
    if target
        .successor_labels()
        .into_iter()
        .any(|label| label == target.label)
    {
        return false;
    }

    let predecessors = predecessors_of(function, &target.label);
    if predecessors.len() != 1 || predecessors[0] != predecessor.label {
        return false;
    }

    target.successor_labels().into_iter().all(|successor| {
        can_rewrite_phi_predecessor(function, successor, &target.label, &predecessor.label)
    })
}

fn merge_linear_block(function: &mut Function, predecessor_index: usize, target_index: usize) {
    let predecessor_label = function.blocks[predecessor_index].label.clone();
    let target_label = function.blocks[target_index].label.clone();
    let successors = function.blocks[target_index]
        .successor_labels()
        .into_iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let target_insts = std::mem::take(&mut function.blocks[target_index].insts);
    let target_terminator = function.blocks[target_index].terminator.take();

    function.blocks.remove(target_index);
    let predecessor_index = if predecessor_index > target_index {
        predecessor_index - 1
    } else {
        predecessor_index
    };
    function.blocks[predecessor_index]
        .insts
        .extend(target_insts);
    function.blocks[predecessor_index].terminator = target_terminator;

    for successor in successors {
        rewrite_phi_predecessor(function, &successor, &target_label, &predecessor_label);
    }
}

pub(super) fn split_phi_edges(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let mut edges = Vec::new();
        for block in &function.blocks {
            let Some(Terminator::Branch {
                then_bb, else_bb, ..
            }) = &block.terminator
            else {
                continue;
            };
            for successor in [then_bb, else_bb] {
                if edge_has_phi_copy(function, &block.label, successor)
                    && !edges.contains(&(block.label.clone(), successor.clone()))
                {
                    edges.push((block.label.clone(), successor.clone()));
                }
            }
        }

        if edges.is_empty() {
            continue;
        }

        let mut used_labels = function
            .blocks
            .iter()
            .map(|block| block.label.clone())
            .collect::<HashSet<_>>();
        let mut next_split_id = 0;
        let mut split_blocks = HashMap::<String, Vec<Block>>::new();
        for (predecessor, successor) in edges {
            let split_label =
                fresh_split_label(&function.label, &mut used_labels, &mut next_split_id);
            for block in &mut function.blocks {
                if block.label == predecessor {
                    if let Some(terminator) = &mut block.terminator {
                        terminator.replace_successor(&successor, &split_label);
                    }
                    break;
                }
            }
            rewrite_phi_predecessor(function, &successor, &predecessor, &split_label);
            split_blocks.entry(predecessor).or_default().push(Block {
                label: split_label,
                insts: Vec::new(),
                terminator: Some(Terminator::Jump { target: successor }),
            });
            changed = true;
        }
        let old_blocks = std::mem::take(&mut function.blocks);
        let split_count = split_blocks.values().map(Vec::len).sum::<usize>();
        let mut new_blocks = Vec::with_capacity(old_blocks.len() + split_count);
        for block in old_blocks {
            let block_label = block.label.clone();
            new_blocks.push(block);
            if let Some(splits) = split_blocks.remove(&block_label) {
                new_blocks.extend(splits);
            }
        }
        function.blocks = new_blocks;
    }
    changed
}

fn edge_has_phi_copy(function: &Function, pred: &str, succ: &str) -> bool {
    let Some(successor) = function.blocks.iter().find(|block| block.label == succ) else {
        return false;
    };
    successor.insts.iter().any(|inst| {
        let Inst::Phi { incoming, .. } = inst else {
            return false;
        };
        incoming.contains_key(pred)
    })
}

fn fresh_split_label(
    function_label: &str,
    used_labels: &mut HashSet<String>,
    next_id: &mut usize,
) -> String {
    loop {
        let label = format!(".L{function_label}.phi_edge.{}", *next_id);
        *next_id += 1;
        if used_labels.insert(label.clone()) {
            return label;
        }
    }
}

pub(super) fn fold_compare_branches(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let use_counts = collect_reg_use_counts(function);
        let compare_defs = collect_compare_defs(function);
        let mut removals = Vec::new();

        for block in &mut function.blocks {
            let Some(Terminator::Branch {
                cond,
                then_bb: _,
                else_bb: _,
            }) = &mut block.terminator
            else {
                continue;
            };
            let BranchCond::Truthy(Operand::Reg(cond_reg)) = cond else {
                continue;
            };
            if use_counts.get(cond_reg).copied().unwrap_or_default() != 1 {
                continue;
            }
            let Some(compare) = compare_defs.get(cond_reg) else {
                continue;
            };
            *cond = BranchCond::Compare {
                op: compare.op,
                lhs: compare.lhs.clone(),
                rhs: compare.rhs.clone(),
            };
            removals.push((compare.block_index, compare.inst_index));
            changed = true;
        }

        removals.sort_unstable();
        removals.dedup();
        for (block_index, inst_index) in removals.into_iter().rev() {
            function.blocks[block_index].insts.remove(inst_index);
        }
    }
    changed
}

#[derive(Clone)]
struct CompareDef {
    block_index: usize,
    inst_index: usize,
    op: CompareOp,
    lhs: Operand,
    rhs: Operand,
}

fn collect_reg_use_counts(function: &Function) -> HashMap<VirtualReg, usize> {
    let mut counts = HashMap::new();
    for block in &function.blocks {
        for inst in &block.insts {
            for reg in inst.uses() {
                *counts.entry(reg).or_insert(0) += 1;
            }
        }
        if let Some(terminator) = &block.terminator {
            for reg in terminator.uses() {
                *counts.entry(reg).or_insert(0) += 1;
            }
        }
    }
    counts
}

fn collect_compare_defs(function: &Function) -> HashMap<VirtualReg, CompareDef> {
    let mut defs = HashMap::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (inst_index, inst) in block.insts.iter().enumerate() {
            let Inst::Binary { op, dst, lhs, rhs } = inst else {
                continue;
            };
            let Some(compare_op) = compare_op_from_binary(*op) else {
                continue;
            };
            defs.insert(
                *dst,
                CompareDef {
                    block_index,
                    inst_index,
                    op: compare_op,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                },
            );
        }
    }
    defs
}

fn compare_op_from_binary(op: BinaryOp) -> Option<CompareOp> {
    match op {
        BinaryOp::Lt => Some(CompareOp::Lt),
        BinaryOp::Gt => Some(CompareOp::Gt),
        BinaryOp::Le => Some(CompareOp::Le),
        BinaryOp::Ge => Some(CompareOp::Ge),
        BinaryOp::Eq => Some(CompareOp::Eq),
        BinaryOp::NotEq => Some(CompareOp::NotEq),
        _ => None,
    }
}

pub(super) fn remove_unused_objects(program: &mut Program) -> bool {
    let mut changed = false;
    for function in &mut program.functions {
        let used_objects = collect_used_objects(function);
        let old_len = function.objects.len();
        function
            .objects
            .retain(|object| used_objects.contains(object));
        changed |= function.objects.len() != old_len;
    }
    changed
}

fn collect_used_objects(function: &Function) -> HashSet<Object> {
    let mut objects = HashSet::new();
    for block in &function.blocks {
        for inst in &block.insts {
            match inst {
                Inst::Load {
                    src: LoadSource::Address(Address::Object(object)),
                    ..
                }
                | Inst::AddrOf { src: object, .. }
                | Inst::Store {
                    dst: Address::Object(object),
                    ..
                }
                | Inst::Zero {
                    dst: Address::Object(object),
                    ..
                } => {
                    objects.insert(object.clone());
                }
                Inst::Load { .. }
                | Inst::Move { .. }
                | Inst::Store { .. }
                | Inst::Zero { .. }
                | Inst::Phi { .. }
                | Inst::Binary { .. }
                | Inst::Call { .. } => {}
            }
        }
    }
    objects
}

fn can_rewrite_phi_predecessor(
    function: &Function,
    target: &str,
    old_pred: &str,
    new_pred: &str,
) -> bool {
    let Some(target_block) = function.blocks.iter().find(|block| block.label == target) else {
        return false;
    };

    target_block.insts.iter().all(|inst| {
        let Inst::Phi { incoming, .. } = inst else {
            return true;
        };
        !incoming.contains_key(old_pred) || !incoming.contains_key(new_pred)
    })
}

fn predecessors_of(function: &Function, target: &str) -> Vec<String> {
    let mut predecessors = Vec::new();
    for block in &function.blocks {
        if block.label == target {
            continue;
        }
        if block
            .successor_labels()
            .into_iter()
            .any(|label| label == target)
            && !predecessors.contains(&block.label)
        {
            predecessors.push(block.label.clone());
        }
    }
    predecessors
}

fn rewrite_phi_predecessor(function: &mut Function, target: &str, old_pred: &str, new_pred: &str) {
    let Some(target_block) = function
        .blocks
        .iter_mut()
        .find(|block| block.label == target)
    else {
        return;
    };

    for inst in &mut target_block.insts {
        let Inst::Phi { incoming, .. } = inst else {
            continue;
        };
        if let Some(value) = incoming.remove(old_pred) {
            incoming.insert(new_pred.to_string(), value);
        }
    }
}
