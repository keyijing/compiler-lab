use std::collections::{HashMap, HashSet};

use crate::ir::{Address, BlockPosition, Function, Inst, LoadSource, Object, Program, VirtualReg};
use crate::opt::loops::{LoopAnalysis, LoopInfo, has_direct_preheader_jump};

pub(super) fn hoist_loop_invariant_code(program: &mut Program) -> bool {
    let pure_functions = program.pure_functions();
    let mut changed = false;

    for function in &mut program.functions {
        let loops = LoopAnalysis::new(function).natural_loops();

        for loop_info in loops {
            changed |= hoist_loop(function, &loop_info, &pure_functions);
        }
    }

    changed
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum DirectMemory {
    Global(String),
    Object(Object),
}

#[derive(Clone, Debug, Default)]
struct LoopFacts {
    written_direct_memory: HashSet<DirectMemory>,
    has_impure_call: bool,
}

fn hoist_loop(
    function: &mut Function,
    loop_info: &LoopInfo,
    pure_functions: &HashSet<String>,
) -> bool {
    if !has_direct_preheader_jump(function, loop_info) {
        return false;
    }

    let loop_defs = loop_info
        .blocks
        .iter()
        .flat_map(|block| function.blocks[block.0].insts.iter())
        .flat_map(Inst::defs)
        .collect::<HashSet<_>>();
    let mut invariant_defs = HashSet::new();
    let mut hoisted_by_block = HashMap::<BlockPosition, Vec<usize>>::new();
    let loop_facts = collect_loop_facts(function, loop_info, pure_functions);

    loop {
        let mut found = false;
        for block in loop_info.sorted_blocks() {
            for (inst_index, inst) in function.blocks[block.0].insts.iter().enumerate() {
                if hoisted_by_block
                    .get(&block)
                    .is_some_and(|insts| insts.contains(&inst_index))
                {
                    continue;
                }
                let can_hoist = can_hoist_inst(inst, &loop_defs, &invariant_defs, pure_functions)
                    || can_hoist_direct_load(inst, &loop_defs, &invariant_defs, &loop_facts);
                if !can_hoist {
                    continue;
                }

                found = true;
                for def in inst.defs() {
                    invariant_defs.insert(def);
                }
                hoisted_by_block.entry(block).or_default().push(inst_index);
            }
        }

        if !found {
            break;
        }
    }

    if hoisted_by_block.is_empty() {
        return false;
    }

    let mut hoisted = Vec::new();
    for block in loop_info.sorted_blocks() {
        let Some(mut inst_indices) = hoisted_by_block.remove(&block) else {
            continue;
        };
        inst_indices.sort_unstable();
        let mut next_hoisted = 0;
        let old_insts = std::mem::take(&mut function.blocks[block.0].insts);
        function.blocks[block.0].insts = old_insts
            .into_iter()
            .enumerate()
            .filter_map(|(inst_index, inst)| {
                if next_hoisted < inst_indices.len() && inst_indices[next_hoisted] == inst_index {
                    next_hoisted += 1;
                    hoisted.push(inst);
                    None
                } else {
                    Some(inst)
                }
            })
            .collect();
    }

    let preheader = &mut function.blocks[loop_info.preheader.0];
    preheader.insts.extend(hoisted);
    true
}

fn collect_loop_facts(
    function: &Function,
    loop_info: &LoopInfo,
    pure_functions: &HashSet<String>,
) -> LoopFacts {
    let mut facts = LoopFacts::default();
    for block in &loop_info.blocks {
        for inst in &function.blocks[block.0].insts {
            match inst {
                Inst::Store { dst, .. } | Inst::Zero { dst, .. } => {
                    if let Some(memory) = direct_memory(dst) {
                        facts.written_direct_memory.insert(memory);
                    }
                }
                Inst::Call { callee, .. } if !pure_functions.contains(callee) => {
                    facts.has_impure_call = true;
                }
                _ => {}
            }
        }
    }
    facts
}

fn can_hoist_inst(
    inst: &Inst,
    loop_defs: &HashSet<VirtualReg>,
    invariant_defs: &HashSet<VirtualReg>,
    pure_functions: &HashSet<String>,
) -> bool {
    if !matches!(
        inst,
        Inst::Move { .. }
            | Inst::Load {
                src: LoadSource::Imm(_) | LoadSource::Label(_),
                ..
            }
            | Inst::AddrOf { .. }
            | Inst::Binary { .. }
            | Inst::Call { dst: Some(_), .. }
    ) {
        return false;
    }
    if let Inst::Call { callee, .. } = inst {
        if !pure_functions.contains(callee) {
            return false;
        }
    }

    inst.uses()
        .into_iter()
        .all(|reg| !loop_defs.contains(&reg) || invariant_defs.contains(&reg))
        && !inst.defs().is_empty()
}

fn can_hoist_direct_load(
    inst: &Inst,
    loop_defs: &HashSet<VirtualReg>,
    invariant_defs: &HashSet<VirtualReg>,
    loop_facts: &LoopFacts,
) -> bool {
    let Inst::Load {
        src: LoadSource::Address(address),
        ..
    } = inst
    else {
        return false;
    };
    let Some(memory) = direct_memory(address) else {
        return false;
    };
    !loop_facts.has_impure_call
        && !loop_facts.written_direct_memory.contains(&memory)
        && inst
            .uses()
            .into_iter()
            .all(|reg| !loop_defs.contains(&reg) || invariant_defs.contains(&reg))
}

fn direct_memory(address: &Address) -> Option<DirectMemory> {
    match address {
        Address::Global(label) => Some(DirectMemory::Global(label.clone())),
        Address::Object(object) => Some(DirectMemory::Object(object.clone())),
        Address::Mem(_) => None,
    }
}
