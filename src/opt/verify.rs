use std::collections::{HashMap, HashSet};

use crate::ir::{BlockPosition, Function, Inst, Program, Terminator, build_cfg};

pub(super) fn verify_program(program: &Program) -> Result<(), String> {
    for function in &program.functions {
        verify_function(function)?;
    }
    Ok(())
}

fn verify_function(function: &Function) -> Result<(), String> {
    verify_unique_block_labels(function)?;
    verify_terminators(function)?;
    verify_single_defs(function)?;
    verify_phis(function)?;
    Ok(())
}

fn verify_unique_block_labels(function: &Function) -> Result<(), String> {
    let mut labels = HashSet::new();
    for block in &function.blocks {
        if !labels.insert(block.label.as_str()) {
            return Err(format!(
                "function `{}` contains duplicate block label `{}`",
                function.label, block.label
            ));
        }
    }
    Ok(())
}

fn verify_terminators(function: &Function) -> Result<(), String> {
    for block in &function.blocks {
        if block.terminator.is_none() {
            return Err(format!(
                "function `{}` block `{}` has no terminator",
                function.label, block.label
            ));
        }
    }
    build_cfg(function)
        .map(|_| ())
        .map_err(|error| format!("function `{}` has invalid CFG: {error}", function.label))
}

fn verify_single_defs(function: &Function) -> Result<(), String> {
    let mut defs = HashSet::new();
    for param in &function.params {
        if !defs.insert(*param) {
            return Err(format!(
                "function `{}` contains duplicate parameter `{param}`",
                function.label
            ));
        }
    }

    for block in &function.blocks {
        for inst in &block.insts {
            for def in inst.defs() {
                if !defs.insert(def) {
                    return Err(format!(
                        "function `{}` defines `{def}` more than once",
                        function.label
                    ));
                }
            }
        }
    }

    Ok(())
}

fn verify_phis(function: &Function) -> Result<(), String> {
    let cfg = build_cfg(function)
        .map_err(|error| format!("function `{}` has invalid CFG: {error}", function.label))?;
    let block_labels = function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.label.as_str(), BlockPosition(index)))
        .collect::<HashMap<_, _>>();

    for (block_index, block) in function.blocks.iter().enumerate() {
        let block_position = BlockPosition(block_index);
        let expected_preds = cfg.predecessors[&block_position]
            .iter()
            .map(|position| function.blocks[position.0].label.as_str())
            .collect::<HashSet<_>>();

        for inst in &block.insts {
            let Inst::Phi { dst, incoming } = inst else {
                continue;
            };

            let mut incoming_preds = HashSet::new();
            for incoming in incoming {
                let Some(predecessor_position) = block_labels.get(incoming.pred.as_str()) else {
                    return Err(format!(
                        "function `{}` phi `{dst}` in block `{}` references unknown predecessor `{}`",
                        function.label, block.label, incoming.pred
                    ));
                };
                if !expected_preds.contains(incoming.pred.as_str()) {
                    return Err(format!(
                        "function `{}` phi `{dst}` in block `{}` has non-predecessor incoming `{}`",
                        function.label, block.label, incoming.pred
                    ));
                }
                if !incoming_preds.insert(incoming.pred.as_str()) {
                    return Err(format!(
                        "function `{}` phi `{dst}` in block `{}` has duplicate incoming `{}`",
                        function.label, block.label, incoming.pred
                    ));
                }
                if matches!(
                    function.blocks[predecessor_position.0].terminator,
                    Some(Terminator::Branch { .. })
                ) {
                    return Err(format!(
                        "function `{}` phi `{dst}` in block `{}` still has a conditional-edge incoming from `{}`",
                        function.label, block.label, incoming.pred
                    ));
                }
            }

            if incoming_preds != expected_preds {
                return Err(format!(
                    "function `{}` phi `{dst}` in block `{}` does not match CFG predecessors",
                    function.label, block.label
                ));
            }
        }
    }

    Ok(())
}
