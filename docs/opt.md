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

Constant propagation uses `ir::analyze_dataflow`; constants are computed by the internal constant-analysis strategy and then stored in the same `Dataflow`, `BlockDataflow`, and `InstDataflow` records as liveness and required-instruction information. There is no separate public constant-analysis entry point.

The pass reads `const_before` for ordinary instruction operands and predecessor block output constants for `Phi` incoming operands. It performs these rewrites:

1. replace virtual-register operands with immediate operands when the data-flow state proves a constant value
2. fold binary instructions with two immediate operands into `LoadSource::Imm`
3. replace branches with immediate conditions by unconditional jumps to the selected successor

The pass intentionally leaves memory addresses unchanged. A virtual register that holds an integer constant is not automatically a valid address base.

Constant branch simplification can expose unreachable blocks. Because the pipeline runs to a fixed point, later cleanup iterations remove those blocks and prune unreachable `Phi` incoming entries.

## 6. Dead Code Elimination

Dead code elimination uses `ir::analyze_dataflow` and reads the `required` bit from each instruction's `InstDataflow` record. The required-instruction analysis starts from observable roots:

1. `Store`
2. `Zero`
3. `Call`
4. registers used by block terminators

It then walks backward through virtual-register definitions and marks each dependency as required. `Phi` nodes are kept only when their result feeds a required instruction or terminator, and their incoming operands are marked only in that case.

The required set is computed by its own strategy under the shared IR data-flow worklist engine, then returned in the combined `InstDataflow` records. After the required set is known, `dce.rs` removes every unmarked instruction in one sweep.
