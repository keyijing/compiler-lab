use std::collections::{HashMap, HashSet};

use crate::ir::{
    BlockPosition, ControlFlowGraph, Function, Inst, Terminator, VirtualReg, build_cfg,
};

pub(super) struct LoopAnalysis {
    cfg: ControlFlowGraph,
    dominators: HashMap<BlockPosition, HashSet<BlockPosition>>,
}

#[derive(Clone, Debug)]
pub(super) struct LoopInfo {
    pub header: BlockPosition,
    pub preheader: BlockPosition,
    pub blocks: HashSet<BlockPosition>,
}

impl LoopInfo {
    pub fn sorted_blocks(&self) -> Vec<BlockPosition> {
        let mut blocks = self.blocks.iter().copied().collect::<Vec<_>>();
        blocks.sort_by_key(|block| block.0);
        blocks
    }
}

impl LoopAnalysis {
    pub fn new(function: &Function) -> Self {
        let cfg = build_cfg(function).expect("loop analysis requires a valid CFG");
        let dominators = compute_dominators(function, &cfg);
        Self { cfg, dominators }
    }

    pub fn natural_loops(&self) -> Vec<LoopInfo> {
        let mut loops = Vec::new();
        let mut seen = HashSet::new();

        for (tail, successors) in &self.cfg.successors {
            for header in successors {
                if !self.dominators[tail].contains(header) {
                    continue;
                }

                let blocks = self.collect_natural_loop(*header, *tail);
                let outside_predecessors = self.cfg.predecessors[header]
                    .iter()
                    .copied()
                    .filter(|pred| !blocks.contains(pred))
                    .collect::<Vec<_>>();
                if outside_predecessors.len() != 1 {
                    continue;
                }

                let loop_info = LoopInfo {
                    header: *header,
                    preheader: outside_predecessors[0],
                    blocks,
                };
                let key = (
                    loop_info.header,
                    loop_info.preheader,
                    loop_info.sorted_blocks(),
                );
                if seen.insert(key) {
                    loops.push(loop_info);
                }
            }
        }

        loops.sort_by_key(|loop_info| loop_info.blocks.len());
        loops
    }

    fn collect_natural_loop(
        &self,
        header: BlockPosition,
        tail: BlockPosition,
    ) -> HashSet<BlockPosition> {
        let mut blocks = HashSet::from([header, tail]);
        let mut worklist = vec![tail];

        while let Some(block) = worklist.pop() {
            for pred in &self.cfg.predecessors[&block] {
                if blocks.insert(*pred) {
                    worklist.push(*pred);
                }
            }
        }

        blocks
    }
}

#[derive(Clone, Debug)]
pub(super) struct LoopValueFacts {
    defined_regs: HashSet<VirtualReg>,
    invariant_regs: HashSet<VirtualReg>,
}

impl LoopValueFacts {
    pub fn new(function: &Function, loop_info: &LoopInfo) -> Self {
        Self {
            defined_regs: loop_defined_regs(function, loop_info),
            invariant_regs: HashSet::new(),
        }
    }

    pub fn is_invariant_reg(&self, reg: VirtualReg) -> bool {
        !self.defined_regs.contains(&reg) || self.invariant_regs.contains(&reg)
    }

    pub fn uses_only_invariant_values(&self, inst: &Inst) -> bool {
        inst.uses()
            .into_iter()
            .all(|reg| self.is_invariant_reg(reg))
    }

    pub fn mark_invariant_defs(&mut self, inst: &Inst) {
        self.invariant_regs.extend(inst.defs());
    }
}

pub(super) fn has_direct_preheader_jump(function: &Function, loop_info: &LoopInfo) -> bool {
    matches!(
        function.blocks[loop_info.preheader.0].terminator,
        Some(Terminator::Jump { ref target })
            if target == &function.blocks[loop_info.header.0].label
    )
}

pub(super) fn loop_def_insts(
    function: &Function,
    loop_info: &LoopInfo,
) -> HashMap<VirtualReg, Inst> {
    loop_info
        .blocks
        .iter()
        .flat_map(|block| function.blocks[block.0].insts.iter())
        .flat_map(|inst| inst.defs().into_iter().map(|def| (def, inst.clone())))
        .collect()
}

fn loop_defined_regs(function: &Function, loop_info: &LoopInfo) -> HashSet<VirtualReg> {
    loop_info
        .blocks
        .iter()
        .flat_map(|block| function.blocks[block.0].insts.iter())
        .flat_map(Inst::defs)
        .collect()
}

fn compute_dominators(
    function: &Function,
    cfg: &ControlFlowGraph,
) -> HashMap<BlockPosition, HashSet<BlockPosition>> {
    let all_blocks = (0..function.blocks.len())
        .map(BlockPosition)
        .collect::<HashSet<_>>();
    let mut dominators = (0..function.blocks.len())
        .map(|index| (BlockPosition(index), all_blocks.clone()))
        .collect::<HashMap<_, _>>();

    if !function.blocks.is_empty() {
        dominators.insert(BlockPosition(0), HashSet::from([BlockPosition(0)]));
    }

    loop {
        let mut changed = false;
        for block_index in 1..function.blocks.len() {
            let block = BlockPosition(block_index);
            let preds = &cfg.predecessors[&block];
            let mut new_doms = preds
                .iter()
                .filter_map(|pred| dominators.get(pred).cloned())
                .reduce(|lhs, rhs| lhs.intersection(&rhs).copied().collect())
                .unwrap_or_default();
            new_doms.insert(block);

            if dominators.get(&block) != Some(&new_doms) {
                dominators.insert(block, new_doms);
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    dominators
}
