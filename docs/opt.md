# Optimization Design

## 1. Scope

The optimization layer lives under `src/opt` and consumes repository IR from `src/ir`.

`src/ir` is responsible for producing raw IR. `src/opt` is responsible for returning an optimized `Program`:

```rust
let raw = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(raw);
```

The optimizer is intentionally conservative. It preserves the IR data model, removes unreachable control-flow structure, propagates integer constants, folds simple constant expressions, and deletes instructions whose results cannot affect observable behavior.

## 2. Source Layout

```text
src/opt/
├── cleanup.rs
├── constprop.rs
├── dce.rs
├── mod.rs
├── pipeline.rs
└── tests.rs
```

Responsibilities:

1. `mod.rs`: module declarations and public optimization entry re-export
2. `cleanup.rs`: CFG cleanup over `ir::Program`
3. `constprop.rs`: IR-level constant propagation and constant folding
4. `dce.rs`: dead code elimination over instruction lists
5. `pipeline.rs`: repeated execution of all optimization passes until fixed point
6. `tests.rs`: optimizer behavior tests

## 3. Pass Pipeline

`opt::optimize_program(program) -> Program` currently runs:

1. remove unreachable blocks
2. remove empty blocks that only forward through an unconditional `Jump`
3. constant propagation and folding
4. dead code elimination

Each pass returns `true` when it changed the program. `pipeline.rs` keeps running the pass list until a full iteration reports no changes, so transformations exposed by earlier passes are picked up by later iterations. For example, DCE can make a forwarding block empty, and the next iteration can remove that block.

## 4. Cleanup Passes

Unreachable block removal starts at the first block in each function and follows `Block::successor_labels()`. Blocks not reached from entry are removed. `Phi` incoming entries whose predecessor blocks were removed are also dropped.

Empty block removal handles blocks shaped like:

```text
B:
  jump C
```

The pass rewrites predecessors of `B` to target `C` directly and removes `B`.

The pass is conservative around `Phi` targets. If removing an empty block would place required phi copies on a conditional edge, or would create duplicate phi predecessors, the block is kept. This matches the backend's current expectation that phi copies are emitted on predecessor `Jump` edges.

## 5. Constant Propagation

Constant propagation owns its constant lattice and transfer rules in `constprop.rs`, and runs them through the shared `ir::analyze_dataflow` worklist. Its `ConstState` is a direct map from tracked registers and word-sized scalar source objects to lattice values.

The per-instruction data-flow record is the instruction's input `ConstState`. The pass reads that state for ordinary instruction operands and predecessor block output constants for `Phi` incoming operands. It performs these rewrites:

1. replace virtual-register operands with immediate operands when the data-flow state proves a constant value
2. replace instructions whose destination register is proven constant by the post-instruction state with `LoadSource::Imm`
3. replace branches with immediate conditions by unconditional jumps to the selected successor
4. replace branches whose true and false successors are the same block by unconditional jumps to that block

The pass intentionally leaves memory addresses unchanged. A virtual register that holds an integer constant is not automatically a valid address base.

Direct stores to word-sized scalar `Object` addresses update the tracked object value, so later direct loads from the same object can fold to immediates. Indirect stores and calls conservatively invalidate tracked object constants because they may write through pointers.

Branch simplification can expose unreachable blocks. Because the pipeline runs to a fixed point, later cleanup iterations remove those blocks and prune unreachable `Phi` incoming entries.

## 6. Dead Code Elimination

Dead code elimination owns its required-instruction analysis in `dce.rs`, and runs it through the shared `ir::analyze_dataflow` worklist. The analysis state tracks both required virtual registers and required source objects. It starts from observable roots:

1. indirect or global `Store`
2. indirect or global `Zero`
3. `Call`
4. registers used by block terminators

It then walks backward through virtual-register definitions and source-object memory dependencies. A direct `Load` from an `Object` marks that object as required only when the loaded register is required. A direct `Store` or `Zero` to an `Object` is kept only when that object's later value is required, and then kills the previous required value for that object. Calls conservatively make all source objects required, and required `AddrOf` instructions also mark their source object as required so stores are preserved around materialized addresses. `Phi` nodes are kept only when their result feeds a required instruction or terminator, and their incoming operands are marked only in that case.

After the required set is known, `dce.rs` removes every unmarked instruction in one sweep.
