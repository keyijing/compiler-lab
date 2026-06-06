# Optimization Design

## 1. Scope

The optimization layer lives under `src/opt` and consumes repository IR from `src/ir`.

`src/ir` is responsible for producing raw IR. `src/opt` is responsible for returning an optimized `Program`:

```rust
let raw = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(raw);
```

Raw IR preserves the operand order produced by lowering. Canonicalization for commutative binary expressions belongs to optimization, where CSE compares value-numbered operands instead of rewriting IR construction.

The optimizer is intentionally conservative. It preserves the IR data model, removes unreachable control-flow structure, promotes safe scalar memory reads and forwards provable memory values to SSA values, propagates integer constants, simplifies local identity instructions, folds local affine algebraic chains, eliminates common pure expressions, performs loop-invariant code motion and induction-variable strength reduction, and deletes instructions whose results cannot affect observable behavior.

## 2. Source Layout

```text
src/opt/
├── algebraic_simplify.rs
├── cleanup.rs
├── constprop.rs
├── copyprop.rs
├── cse.rs
├── dce.rs
├── induction.rs
├── licm.rs
├── loops.rs
├── mem2reg.rs
├── mod.rs
├── phi.rs
├── pipeline.rs
├── simplify.rs
├── tests.rs
└── verify.rs
```

Responsibilities:

1. `mod.rs`: module declarations and public optimization entry re-export
2. `cleanup.rs`: CFG cleanup over `ir::Program`
3. `constprop.rs`: IR-level constant propagation and constant folding
4. `mem2reg.rs`: promotion of safe scalar source objects and forwarding of provable scalar memory loads to SSA virtual registers
5. `phi.rs`: redundant `Phi` simplification into ordinary copy or load instructions
6. `simplify.rs`: local instruction simplification
7. `algebraic_simplify.rs`: local affine algebraic simplification for expressions shaped like `imm1 * Reg + imm2`
8. `cse.rs`: value-numbered common subexpression elimination for pure IR values
9. `copyprop.rs`: virtual-register copy propagation and copy removal
10. `loops.rs`: reusable loop analysis utilities such as natural-loop discovery and shared loop-value facts
11. `licm.rs`: loop-invariant code motion for pure computations and safe direct loads
12. `induction.rs`: loop induction-variable recognition and strength reduction for affine derived values
13. `dce.rs`: dead code elimination over instruction lists
14. `pipeline.rs`: repeated execution of all optimization passes until fixed point
15. `verify.rs`: internal optimizer invariant checking
16. `tests.rs`: optimizer behavior tests

## 3. Pass Pipeline

`opt::optimize_program(program) -> Program` currently runs:

1. remove unreachable blocks
2. remove empty blocks that only forward through an unconditional `Jump`
3. simplify branches whose true and false successors are the same block
4. merge linear single-predecessor blocks
5. promote safe scalar source object loads and forward safe scalar memory loads to SSA virtual registers
6. split conditional edges that feed `Phi` nodes
7. constant propagation and folding
8. local instruction simplification
9. affine algebraic simplification
10. value-numbered common subexpression elimination
11. simplify redundant `Phi` nodes exposed by CSE and earlier passes
12. virtual-register copy propagation and copy removal
13. loop-invariant code motion
14. induction-variable strength reduction
15. fold single-use comparison values into branch conditions
16. dead code elimination
17. remove source objects no longer referenced by IR instructions

Each pass returns `true` when it changed the program. `pipeline.rs` keeps running the pass list until a full iteration reports no changes, so transformations exposed by earlier passes are picked up by later iterations. For example, DCE can make a forwarding block empty, and the next iteration can remove that block.

After the fixed point, `verify.rs` checks optimizer invariants before the program is returned. The verifier checks block-label uniqueness, terminator presence, CFG validity, single-definition SSA shape, `Phi` predecessor consistency, and the backend-facing constraint that no `Phi` incoming copy remains on a conditional branch edge.

`Phi` incoming values are represented as a map from predecessor label to operand. Optimization passes update that map directly when pruning unreachable predecessors, rewriting forwarding-block labels, propagating constants or value numbers through phi inputs, and building backend phi-copy edges. Any pass that needs stable presentation order sorts labels at the formatting or assertion boundary rather than relying on map iteration order.

## 4. Cleanup Passes

Unreachable block removal starts at the first block in each function and follows `Block::successor_labels()`. Blocks not reached from entry are removed. `Phi` incoming entries whose predecessor blocks were removed are also dropped.

Empty block removal handles blocks shaped like:

```text
B:
  jump C
```

The pass rewrites predecessors of `B` to target `C` directly and removes `B`.

The pass is conservative around `Phi` targets. If removing an empty block would place required phi copies on a conditional edge, or would create duplicate phi predecessors, the block is kept. This matches the backend's current expectation that phi copies are emitted on predecessor `Jump` edges.

The cleanup module also splits conditional edges that feed `Phi` nodes. A branch edge like `B -> C` becomes `B -> S -> C`, and `Phi` incoming predecessor labels are updated from `B` to `S`. This keeps backend phi copies on unconditional jump edges.

Cleanup also normalizes branches whose true and false targets are the same block into a plain `Jump`. This runs after empty-block removal because forwarding-block rewrites can turn two distinct branch targets into the same target. Running this normalization before mem2reg keeps phi placement from seeing duplicate logical predecessor edges.

Cleanup also folds a comparison instruction used only by a truthy branch into the branch's two-operand comparison condition, removing the now-redundant comparison instruction. It leaves the comparison value in place when any other instruction, return, branch, or phi incoming still needs the 0/1 result.

Cleanup also merges linear blocks shaped like `A: jump B` when `B` has exactly one predecessor, does not contain `Phi` nodes, and can be removed without creating duplicate successor `Phi` incoming entries. The merged block keeps `A`'s label, appends `B`'s instructions, adopts `B`'s terminator, and rewrites successor `Phi` incoming predecessor labels from `B` to `A` when needed.

Cleanup also prunes `Function::objects` entries that no remaining instruction references through direct object loads, stores, zeros, or `AddrOf`. This keeps optimized IR object lists aligned with backend frame layout instead of making frame layout rediscover unused source objects.

## 5. Constant Propagation

Constant propagation owns its constant lattice and transfer rules in `constprop.rs`, and runs them through the shared `ir::analyze_dataflow` worklist. Its `ConstState` is a direct map from tracked registers and word-sized scalar source objects to lattice values.

The per-instruction data-flow record is the instruction's input `ConstState`. The pass reads that state for ordinary instruction operands and predecessor block output constants for `Phi` incoming operands. It performs these rewrites:

1. replace virtual-register operands with immediate operands when the data-flow state proves a constant value
2. replace instructions whose destination register is proven constant by the post-instruction state with `LoadSource::Imm`
3. replace branches with immediate conditions by unconditional jumps to the selected successor

The pass intentionally leaves memory addresses unchanged. A virtual register that holds an integer constant is not automatically a valid address base.

Direct stores to word-sized scalar `Object` addresses update the tracked object value, so later direct loads from the same object can fold to immediates. Indirect stores and calls conservatively invalidate tracked object constants because they may write through pointers.

Branch simplification can expose unreachable blocks. Because the pipeline runs to a fixed point, later cleanup iterations remove those blocks and prune unreachable `Phi` incoming entries.

## 6. Mem2Reg

`mem2reg.rs` promotes safe scalar memory reads into SSA virtual registers. It first handles local source `Object` storage, then forwards scalar loads from any memory location whose base and byte offset can be proven from pointer facts. Shared helper routines for phi register allocation and operand assignment live at the end of the file.

For local objects, the pass promotes word-sized `Object` storage into SSA virtual registers when the object's address is never materialized with `AddrOf`. The pass only runs on objects that still have direct object loads, stores, or zeros; objects with partial-width `Zero` operations are left in memory.

Each promotable `Object` is analyzed independently with the shared data-flow framework. The analysis computes that object's value at each block entry, block exit, and instruction input. Direct stores update the current promoted value to the stored operand, 4-byte zeros update it to immediate zero, and direct loads are rewritten to a move or immediate load from the current value.

At multi-predecessor block entries, the data-flow merge uses a preallocated `Phi` destination for that object as the block's incoming value. The rewrite step inserts those `Phi` nodes with one incoming value for each CFG predecessor; redundant phis are left for the phi simplification pass. Entry values are initialized with a synthetic zero register, giving possible uninitialized scalar loads a deterministic value while still removing the stack object.

Because phi placement is data-flow based rather than dominance-frontier/liveness pruned, mem2reg can create phi nodes at multi-predecessor blocks where a pruned SSA construction would not. Later phi simplification, DCE, and fixed-point cleanup remove many of them, but some extra phi/copy traffic can survive when the merged value is still live and the backend cannot coalesce the resulting moves.

This pass does not remove entries from `Function::objects` directly. Later cleanup prunes source objects that no remaining IR instruction references, so optimized IR dumps do not list stack objects that frame layout will never allocate.

For other memory, mem2reg performs conservative load forwarding rather than full store promotion. It models word-sized memory places as a global, local object, or unknown SSA base-register plus a byte offset. Pointer facts are derived from `LoadSource::Label`, `AddrOf`, copies, and constant `Add`/`Sub` offsets; unresolved indirect addresses can still be tracked by their exact SSA base register and memory offset, such as repeated `0(R1)` loads.

Direct and resolved indirect `Store` instructions update the tracked memory value when they write the exact word-sized place, and 4-byte `Zero` instructions update it to immediate zero. Later direct or resolved indirect loads from that same place can be rewritten to a move, immediate load, or phi value. A memory load also makes the post-load value known as that load's destination register, so repeated loads after an invalidating operation can still forward to the first reload. Global and indirect stores remain in the IR because memory effects can be observable; this phase only removes loads. Stores, zeros, or calls that may touch the tracked place but cannot be proven exact invalidate the tracked value. When all known predecessor values at a merge disagree, the pass inserts a `Phi`; when any predecessor value is unknown, the merged value is unknown and loads stay in memory until a load or exact write establishes a new known value.

## 7. Phi Simplification

`phi.rs` removes redundant `Phi` nodes after other passes expose simpler SSA structure.

When all non-self incoming values for a phi are the same virtual register, the phi is rewritten to a plain `Move` from that register to the phi destination. Incoming values equal to the phi destination are ignored when looking for a common value, so loop-carried phis such as `R2 = phi(R1, R2)` can collapse to `R2 = move R1`. The pass does not perform global use replacement itself; later copy propagation removes redundant copies and updates uses.

When all non-self incoming values are the same immediate, the phi is rewritten to a plain immediate load so later constant propagation and DCE can fold and remove it without forcing an immediate into IR positions that require a virtual register, such as memory address bases.

The pass runs after CSE in the main pipeline so merge phis introduced by CSE, along with phis exposed by earlier fixed-point iterations, can collapse before copy propagation.

## 8. Local Instruction Simplification

Local instruction simplification owns single-instruction algebraic rewrites in `simplify.rs`. It does not perform CFG analysis, copy propagation, or global replacement. Instead, it rewrites an instruction into an equivalent simpler instruction and leaves any resulting copies for copy propagation.

Identity binary operations become `Move` instructions when one operand is a virtual register and the other operand is a neutral immediate. Examples include:

```text
R2 = add R1, 0  ->  R2 = move R1
R3 = sub R1, 0  ->  R3 = move R1
R4 = mul R1, 1  ->  R4 = move R1
R5 = and R1, R1 ->  R5 = move R1
R6 = or R1, R1  ->  R6 = move R1
```

Annihilating binary operations with immediate operands become immediate loads when the result is independent of the register operand. Examples include:

```text
R2 = mul R1, 0  ->  R2 = load 0
R3 = and R1, 0  ->  R3 = load 0
R4 = or R1, -1  ->  R4 = load -1
R5 = mod R1, 1  ->  R5 = load 0
R6 = mod R1, -1 ->  R6 = load 0
```

Simplification also handles a few SysY undefined arithmetic cases by choosing compact deterministic IR results: `div 0, R1` becomes `load 0`, `div R1, 0` becomes `load -1`, and `mod R1, 0` becomes `move R1`. Multiplication or division by `-1` is rewritten as `sub 0, R1`, leaving the ordinary binary emitter to produce the final negation instruction.

The pass also folds same-register comparisons and inverse pairs where the result is known without data-flow facts:

```text
R2 = sub R1, R1    ->  R2 = load 0
R3 = xor R1, R1    ->  R3 = load 0
R4 = eq R1, R1     ->  R4 = load 1
R5 = not_eq R1, R1 ->  R5 = load 0
```

The IR is strict SSA, so simplification assumes the destination register is a fresh definition rather than an in-place update of one of the operands.

## 9. Affine Algebraic Simplification

Affine algebraic simplification owns local multi-instruction arithmetic rewrites in `algebraic_simplify.rs`. It scans each basic block forward and keeps a conservative table from virtual registers to affine forms:

```text
R = scale * base + offset
```

The pass recognizes affine values produced by `Move`, immediate `Load`, and `Add`, `Sub`, or `Mul` instructions where at most one side depends on a non-constant base register. It uses checked arithmetic when combining scales and offsets; if an immediate calculation would overflow, the rewrite is skipped.

When an affine value can be represented by one instruction, the pass rewrites directly. Examples include:

```text
R2 = add R1, 4
R3 = add R2, 5  ->  R3 = add R1, 9

R2 = mul R1, 4
R3 = add R2, 8  ->  R3 = add R2, 8
```

For affine forms that require both a scaled base and an offset, the pass only materializes a new scaled register when the source affine register being consumed is used once. This keeps the transformation from adding extra work for values that still need the original form elsewhere. Later DCE removes the now-dead intermediate definition when the rewrite is profitable at the IR level.

The pass also rewrites indirect memory addresses on loads, stores, and zeroing operations. If a memory access is shaped like `imm(reg)` and `reg` is known as `k * base + b`, it can become `imm + b(k * base)`. When a register already holds `k * base`, the pass reuses it as the memory base. Otherwise, it materializes that scaled base only for a single-use affine source. The folded memory offset must still fit the backend's signed 12-bit load/store immediate range, so the rewrite is skipped unless `imm + b` is in `[-2048, 2047]`.

Affine tracking is local to one basic block. The pass does not look through `Phi` nodes, calls, memory loads, or non-arithmetic operations, and it does not try to prove global profitability through register-pressure analysis. It is intended as a conservative canonicalization step before CSE, copy propagation, and DCE.

## 10. Value-Numbered Common Subexpression Elimination

Common subexpression elimination owns its value-numbering analysis in `cse.rs`, and runs it through the shared `ir::analyze_dataflow` worklist. The analysis keeps a per-function value interner in the mutable analysis strategy. Structural `ValueKey` entries are stored once in that interner and assigned dense `usize` value ids. The first data-flow pass maps virtual registers to value ids and records the value defined by each instruction. Nested expressions such as binary operations and pure calls store child value ids rather than recursively embedding whole value trees, so equality checks stay shallow.

The value-numbering analysis tracks:

1. virtual-register identity values for parameters and unknown definitions
2. copy values from `Move`
3. integer immediate values from `LoadSource::Imm`
4. global label address values from `LoadSource::Label`
5. `AddrOf(Object)` values
6. `Binary` expressions over value-numbered operands
7. calls to functions proven pure by `Program::pure_functions()`, keyed by callee and value-numbered arguments

Commutative binary operations get a stable operand order after their operands have been converted to value ids. This lets equivalent operations such as `a + b` and `b + a` share a value even when earlier rewrites made `a` and `b` available through different virtual-register names. Non-commutative operations such as subtraction keep their original operand order.

`Phi` nodes are handled on predecessor edges before successor states are merged. If incoming edge values agree on the same value key, the phi destination can share that value; if a phi is already present as the common leader for a merge value, later equivalent expressions can reuse it. After value numbering, CSE considers each value independently and runs a lightweight availability analysis whose state is only the register currently holding that value. When every predecessor already has a leader for a value that the merge block is about to recompute, CSE can insert a new `Phi` to materialize a merge leader and remove the recomputation. This is a small PRE-style extension rather than full partial redundancy elimination: it only handles values available on every predecessor and only when the current block immediately wants that value.

When deciding which values to rewrite, CSE skips immediate values and register-identity values directly. Register copies are handled by `copyprop.rs`, and immediate values are left to constant propagation and local simplification. For repeated structural values such as labels, addresses, binary expressions, and pure calls, CSE rewrites the repeated instruction into a `Move` from the earlier leader register instead of globally replacing uses itself. This keeps CSE focused on value discovery and leaves copy cleanup to the dedicated copy propagation pass.

Memory loads are not tracked as common expressions, so stores, zeroing, and impure calls do not need alias-based kills in this pass. Pure calls are eligible only when they have a destination register and the callee is in the conservative pure-function set, so calls with side effects keep their original instruction and value identity.

## 11. Copy Propagation

`copyprop.rs` removes virtual-register copies produced by phi simplification, local simplification, CSE, and mem2reg forwarding. It scans each function for `Move { dst, src }` instructions, resolves copy chains to their final source register, rewrites instruction operands, phi incoming operands, terminator operands, call arguments, and indirect memory address bases, then removes copy instructions whose destination was replaced.

The pass is intentionally limited to register-to-register copies. It does not fold immediates or memory loads, and it relies on strict SSA form to make replacing every use of a copied destination safe.

## 12. Loop-Invariant Code Motion

Loop-invariant code motion in `licm.rs` uses `loops.rs` to identify natural loops from CFG back edges and dominator information. The pass only moves instructions to an existing single-predecessor preheader when that preheader jumps directly to the loop header, preserving the existing structured loop shape.

Natural-loop discovery first computes dominator sets for every block. Any edge `tail -> header` where `header` dominates `tail` is treated as a back edge. Starting from that back edge, `loops.rs` collects the natural loop by walking predecessors backward from `tail` until reaching `header`, then keeps the loop only when the header has exactly one predecessor outside the collected loop. That outside predecessor is the loop preheader used by LICM and later loop passes.

Loop passes share `LoopValueFacts` from `loops.rs` to answer whether a virtual register is loop-invariant. The helper treats values defined outside the loop as invariant, and lets passes mark loop-local definitions as invariant after their operands have been proven invariant. LICM uses this to grow its hoistable set, while induction-variable strength reduction uses the same facts to classify affine offset terms.

The pass consumes the conservative pure-function set exposed by `ir::Program`. Stores, zeroing, direct memory loads, and calls to unknown or impure functions make a function impure; recursive functions remain pure when their bodies only call pure defined functions and perform pure arithmetic/control computation.

Within each loop, LICM hoists invariant `Move`, immediate/label loads, `AddrOf`, `Binary`, and calls to pure functions. It also hoists direct object/global loads when the loop does not directly write the same object/global and does not contain impure calls. This catches cases such as loading a loop-invariant global scalar before a pure call while avoiding memory reads that can obviously be changed inside the loop.

## 13. Induction-Variable Strength Reduction

Induction-variable strength reduction in `induction.rs` reuses the same natural-loop information and loop-value facts as LICM. It runs after LICM, so loop-invariant setup work has already had a chance to move into the preheader.

The pass is deliberately narrow. It only rewrites loops that already have:

1. a direct preheader jump into the loop header
2. one preheader predecessor plus one or more in-loop latches
3. latch blocks that jump directly back to the header

A basic induction variable is recognized as a header `Phi` whose preheader incoming value is the initial value and whose latch incoming value is defined in the loop as:

```text
iv.next = add iv, step
iv.next = add step, iv
iv.next = sub iv, step
```

The step must be a non-zero immediate. This covers the common SSA loop shape produced after mem2reg, phi simplification, and cleanup.
When a loop has multiple latch predecessors, all latch incoming values for a basic induction variable must use the same non-zero immediate step.

After finding basic induction variables, the pass scans definitions inside the loop and recognizes affine expressions relative to each induction variable:

```text
derived = scale * iv + invariant_offset
```

The affine recognizer follows `Move`, immediate `Load`, and `Add`, `Sub`, or `Mul` instructions where at most one side depends on the induction variable. The offset may contain constants and virtual registers not defined by the loop, so values such as `iv + param`, `(iv + param) * 4`, and `iv * stride` are treated as derived induction variables when `stride` is loop-invariant. Loop-local expressions whose operands are all invariant can also contribute to the offset when they reduce to constants and loop-external registers. Multiplication can scale an affine value by a proven invariant expression as long as the result stays linear in invariant registers; products that would require multiplying two independent invariant registers are skipped. All scale, offset, and update-delta arithmetic is checked; if an immediate calculation would overflow, the candidate is skipped. Candidates are also skipped when they are the induction update register itself, when the derived value has no loop use, or when the expression is just the original `iv`.

For each accepted derived value, the pass creates a new reduced induction variable:

```text
preheader:
  init.reduced = scale * init + invariant_offset

header:
  reduced = phi [init.reduced, preheader], [reduced.next, latch]

...

latch:
  reduced.next = add reduced, step * scale
```

Loop uses of the original derived register are rewritten to use `reduced`. The original multiply/add chain is left in place initially; ordinary DCE removes it once it becomes unused. When the original induction initial value and invariant offset are immediate-only, the reduced initial value is folded to an immediate phi input. Otherwise, the pass materializes the needed scale and offset instructions in the preheader.

Example:

```text
loop:
  i = phi [0, entry], [i.next, body]

body:
  x = mul i, 4
  store x, @sink
  i.next = add i, 1
  jump loop
```

becomes, after strength reduction and later DCE:

```text
loop:
  i = phi [0, entry], [i.next, body]
  x.reduced = phi [0, entry], [x.next, body]

body:
  store x.reduced, @sink
  i.next = add i, 1
  x.next = add x.reduced, 4
  jump loop
```

This reduces per-iteration multiplication into addition while preserving strict SSA form. The pass does not currently insert missing preheaders, handle latches with different update steps, perform loop-exit canonical induction-variable elimination, or use a register-pressure/profitability model.

## 14. Dead Code Elimination

Dead code elimination owns its required-instruction analysis in `dce.rs`, and runs it through the shared `ir::analyze_dataflow` worklist. The analysis state tracks both required virtual registers and required source objects. It starts from observable roots:

1. indirect or global `Store`
2. indirect or global `Zero`
3. `Call`
4. registers used by block terminators

It then walks backward through virtual-register definitions and source-object memory dependencies. A direct `Load` from an `Object` marks that object as required only when the loaded register is required. A direct `Store` or `Zero` to an `Object` is kept only when that object's later value is required, and then kills the previous required value for that object. Calls conservatively make all source objects required, and required `AddrOf` instructions also mark their source object as required so stores are preserved around materialized addresses. `Phi` nodes are kept only when their result feeds a required instruction or terminator. Their incoming operands are edge-sensitive: an incoming value is marked required only along the predecessor edge that supplies that value, rather than being treated as live on every predecessor of the phi block.

After the required set is known, `dce.rs` removes every unmarked instruction in one sweep.

## 15. Current Gaps

The optimizer is intentionally conservative, and several existing passes still leave optimization opportunities on the table:

1. CFG cleanup removes unreachable, forwarding, and simple linear blocks, but it still does not do full jump threading or branch-to-branch simplification.
2. Constant propagation is path-insensitive. It can fold branches after constants are proven, but it does not combine reachability and constants the way sparse conditional constant propagation would.
3. Local and affine simplification cover common identities and single-base affine chains, but they are not complete algebraic simplifiers and do not include a full target-aware cost model.
4. CSE has a narrow PRE-style merge-phi extension, but it does not perform full partial redundancy elimination for values that are available on only some paths or first become useful in later descendant blocks.
5. Mem2Reg only fully promotes word-sized local objects whose address never escapes. It does not split aggregate objects or promote independent fields inside larger storage, and its unpruned phi placement can leave extra copy traffic compared with a dominance-frontier construction. Global handling is deliberately limited to direct scalar load forwarding and keeps global stores visible.
6. LICM currently uses existing preheaders instead of inserting new loop guards or preheaders.
7. Induction-variable strength reduction only handles affine integer recurrences with direct latches that share one immediate step, and does not yet do full induction-variable elimination, exit-value rewriting, or target-aware profitability.
8. The backend still relies on later assembly peephole cleanup, but register allocation now uses pressure-aware conservative coalescing for legal `Move` and `Phi` edge-copy webs, plus ABI argument/return-register preferences, before code generation. Spilled immediates, labels, and stack-object addresses are rematerialized instead of stored in spill slots.

## 16. Roadmap

The next optimization work should proceed in small, verifiable steps:

1. Strengthen CFG cleanup with jump threading and branch-to-branch simplification, while preserving the backend constraint that phi copies sit on unconditional jump edges.
2. Add a sparse conditional constant propagation pass, then decide whether it should replace or complement the current dense constant propagation.
3. Strengthen alias-aware memory forwarding and dead-store elimination for direct object and global accesses without weakening observable side effects.
4. Add SROA for local aggregate objects, feeding the resulting scalar pieces back into mem2reg.
5. Extend loop-aware optimizations with richer induction-variable simplification, including latch-specific steps where safe and exit-value rewriting when all uses can be preserved.
6. Continue improving register allocation with explicit IR live-range splitting, broader rematerialization, or a full coalescing worklist if the current conservative coalescing and pressure-aware spill ordering leave too much copy or spill traffic.
