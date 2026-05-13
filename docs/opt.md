# Optimization Design

## 1. Scope

The optimization layer lives under `src/opt` and consumes repository IR from `src/ir`.

`src/ir` is responsible for producing raw IR. `src/opt` is responsible for returning an optimized `Program`:

```rust
let raw = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(raw);
```

Raw IR preserves the operand order produced by lowering. Canonicalization for commutative binary expressions belongs to optimization, where CSE compares value-numbered operands instead of rewriting IR construction.

The optimizer is intentionally conservative. It preserves the IR data model, removes unreachable control-flow structure, propagates integer constants, simplifies local identity instructions, eliminates common pure expressions, and deletes instructions whose results cannot affect observable behavior.

## 2. Source Layout

```text
src/opt/
├── cleanup.rs
├── constprop.rs
├── cse.rs
├── dce.rs
├── mod.rs
├── pipeline.rs
├── simplify.rs
└── tests.rs
```

Responsibilities:

1. `mod.rs`: module declarations and public optimization entry re-export
2. `cleanup.rs`: CFG cleanup over `ir::Program`
3. `constprop.rs`: IR-level constant propagation and constant folding
4. `simplify.rs`: local instruction simplification
5. `cse.rs`: value-numbered common subexpression elimination for pure IR values
6. `dce.rs`: dead code elimination over instruction lists
7. `pipeline.rs`: repeated execution of all optimization passes until fixed point
8. `tests.rs`: optimizer behavior tests

## 3. Pass Pipeline

`opt::optimize_program(program) -> Program` currently runs:

1. remove unreachable blocks
2. remove empty blocks that only forward through an unconditional `Jump`
3. constant propagation and folding
4. local instruction simplification
5. value-numbered common subexpression elimination
6. dead code elimination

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

## 6. Local Instruction Simplification

Local instruction simplification owns single-instruction algebraic rewrites in `simplify.rs`. It does not perform CFG analysis, copy propagation, or global replacement. Instead, it rewrites an instruction into an equivalent simpler instruction and leaves any resulting copies for later value-numbered CSE and DCE.

Identity binary operations become `Move` instructions when one operand is a virtual register and the other operand is a neutral immediate. Examples include:

```text
R2 = add R1, 0  ->  R2 = move R1
R3 = sub R1, 0  ->  R3 = move R1
R4 = mul R1, 1  ->  R4 = move R1
```

Annihilating binary operations with immediate operands become immediate loads when the result is independent of the register operand. Examples include:

```text
R2 = mul R1, 0  ->  R2 = load 0
R3 = and R1, 0  ->  R3 = load 0
R4 = or R1, -1  ->  R4 = load -1
```

The IR is strict SSA, so simplification assumes the destination register is a fresh definition rather than an in-place update of one of the operands.

## 7. Value-Numbered Common Subexpression Elimination

Common subexpression elimination owns its value-numbering analysis in `cse.rs`, and runs it through the shared `ir::analyze_dataflow` worklist. The analysis state maps virtual registers to structural value keys and maps each available value key to the virtual register that already holds the value.

The pass currently tracks:

1. virtual-register identity values for parameters and unknown definitions
2. copy values from `Move`
3. integer immediate values from `LoadSource::Imm`
4. global label address values from `LoadSource::Label`
5. `AddrOf(Object)` values
6. `Binary` expressions over value-numbered operands

Commutative binary operations get a stable operand order after their operands have been converted to value keys. This lets equivalent operations such as `a + b` and `b + a` share a value even when earlier rewrites made `a` and `b` available through different virtual-register names. Non-commutative operations such as subtraction keep their original operand order.

`Phi` nodes are handled on predecessor edges before successor states are merged. If incoming edge values agree on the same value key, the phi destination can share that value; if a phi is already present as the common leader for a merge value, later equivalent expressions can reuse it. The pass still does not insert new `Phi` nodes, so expressions computed separately in different branches are not reused after a merge unless an existing phi materializes the merged value.

When a repeated expression is found, the later destination register is replaced by the earlier leader register and the repeated instruction is removed. Use replacement covers ordinary operands, `Phi` incoming operands, terminators, call arguments, and indirect memory address bases. Memory loads are not tracked as common expressions, so stores, zeroing, and calls do not need alias-based kills in this pass.

## 8. Dead Code Elimination

Dead code elimination owns its required-instruction analysis in `dce.rs`, and runs it through the shared `ir::analyze_dataflow` worklist. The analysis state tracks both required virtual registers and required source objects. It starts from observable roots:

1. indirect or global `Store`
2. indirect or global `Zero`
3. `Call`
4. registers used by block terminators

It then walks backward through virtual-register definitions and source-object memory dependencies. A direct `Load` from an `Object` marks that object as required only when the loaded register is required. A direct `Store` or `Zero` to an `Object` is kept only when that object's later value is required, and then kills the previous required value for that object. Calls conservatively make all source objects required, and required `AddrOf` instructions also mark their source object as required so stores are preserved around materialized addresses. `Phi` nodes are kept only when their result feeds a required instruction or terminator, and their incoming operands are marked only in that case.

After the required set is known, `dce.rs` removes every unmarked instruction in one sweep.
