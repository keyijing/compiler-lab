use std::collections::{HashMap, HashSet};

use crate::ir::{Block, Function, Inst, Program, Terminator};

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
                incoming.retain(|incoming| reachable.contains(&incoming.pred));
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
        incoming
            .iter()
            .any(|incoming| incoming.pred == predecessors[0])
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

fn edge_has_phi_copy(function: &Function, pred: &str, succ: &str) -> bool {
    let Some(successor) = function.blocks.iter().find(|block| block.label == succ) else {
        return false;
    };
    successor.insts.iter().any(|inst| {
        let Inst::Phi { incoming, .. } = inst else {
            return false;
        };
        incoming.iter().any(|incoming| incoming.pred == pred)
    })
}

fn fresh_split_label(
    function_label: &str,
    used_labels: &mut HashSet<String>,
    next_id: &mut usize,
) -> String {
    loop {
        let label = format!("{function_label}_phi_edge.{}", *next_id);
        *next_id += 1;
        if used_labels.insert(label.clone()) {
            return label;
        }
    }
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
        for incoming in incoming {
            if incoming.pred == old_pred {
                incoming.pred = new_pred.to_string();
            }
        }
    }
}
