# Backend Design

## 1. Scope

The backend consumes the unified `ir::Program`, allocates physical registers, lays out the stack frame, and emits RISC-V assembly text.

## 2. Entry Flow

```text
ir::Program
-> opt::optimize_program
-> ir::Program
-> backend::generate_allocated_program
-> backend::AllocatedProgram
-> backend::generate_riscv_program
-> backend::asm::AsmProgram
-> backend peephole cleanup
-> backend::asm::AsmProgram
-> backend::generate_riscv_text
```

Public entries:

```rust
let program = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(program);
let allocation = lab::backend::generate_allocated_program(&program)?;
let asm = lab::backend::generate_riscv_program(&program)?;
let text = lab::backend::generate_riscv_text(&program)?;
```

The backend expects an `ir::Program` whose CFG has been normalized by the optimization layer used by the compiler pipeline. Tests may still construct backend IR by hand, but source-lowered programs should pass through `opt::optimize_program` before register allocation or emission.

## 3. Source Layout

```text
src/backend/
├── asm.rs
├── emit.rs
├── error.rs
├── frame.rs
├── lower.rs
├── peephole.rs
├── mod.rs
├── regalloc.rs
└── tests.rs
```

Responsibilities:

1. `regalloc.rs`: interference graph construction and physical register assignment
2. `frame.rs`: stack-frame layout for source objects, spills, saved registers, return address, and outgoing arguments
3. `emit.rs`: allocated IR to concrete RISC-V assembly
4. `peephole.rs`: small assembly cleanup passes after emission
5. `asm.rs`: printable assembly representation
6. `lower.rs`: public orchestration functions

## 4. Register Allocation

The backend performs register allocation before assembly emission.

Current allocation strategy:

1. `regalloc.rs` computes liveness for the function through the shared IR data-flow worklist.
2. `regalloc.rs` computes a register-pressure summary from instruction live sets. Live sets that exceed the allocatable register count add pressure cost to the values they contain, with loop-weighted blocks contributing more.
3. `regalloc.rs` builds an interference graph over all `VirtualReg` values.
4. `regalloc.rs` computes a spill cost for each virtual register from weighted uses and definitions. Blocks inside simple layout back-edges are treated as hotter than straight-line blocks, while cheap rematerializable values such as immediates, labels, and stack-object addresses receive a lower spill cost.
5. `AllocationHints` collects placement preferences. Ordinary `Move` instructions and virtual-register `Phi` incoming edges create weighted virtual-register affinity edges; function parameters, call arguments, call results, and return values create ABI physical-register affinities.
6. The allocator conservatively coalesces non-interfering move/phi webs before coloring. A merge is skipped when the classes interfere, when it would block an existing ABI physical-register preference, or when a Briggs-style high-degree check predicts that the merged class is too constrained.
7. Coalesced classes are sorted by descending spill-cost/pressure/degree priority, with class degree and representative virtual-register id as stable tie-breakers.
8. The allocator greedily assigns each coalesced class to a physical register, then expands the class location back to every member `VirtualReg`. Normal register priority is `a0` through `a7`, then `t3` through `t6`, then `s0` through `s11`.
9. A physical register is available only if no already-colored interference class uses it, and no fixed physical-register node blocks that register.
10. If no physical register is available, the class is marked as spilled.

The allocator records each virtual register as:

1. `RegLocation::Phys(Reg)`
2. `RegLocation::Spill`

The interference graph is conservative:

1. every virtual register and allocatable physical register appears as a graph node, even if it has no edges
2. every instruction definition interferes with every distinct virtual register live after that instruction
3. function parameters that are live at entry interfere with other live entry parameters
4. values live across a call interfere with caller-saved `a` and `t` physical-register nodes
5. values that would be overwritten by fixed argument or return-register emission interfere with those physical-register nodes

The liveness result comes from a register-allocation-specific analysis that calls the shared `ir::analyze_dataflow` worklist. `regalloc.rs` owns the liveness merge and block transfer rules, while `dataflow.rs` still owns CFG traversal and convergence. Register allocation consumes the function entry live set for parameter constraints and instruction-level `live_after` sets for definition interference; it does not add general pairwise edges between all values in every live set. `Phi` incoming operands are treated as edge uses on the predecessor-to-successor CFG edge, so a value used by a `Phi` is live out of only the predecessor block that supplies that incoming value. Those same `Phi` edge operands become virtual affinities in `AllocationHints`, feeding conservative coalescing before coloring and later biasing color choice when another class has already been assigned.

The `a` and `t` registers are caller-saved. The allocator may use `a0-a7` and `t3-t6` for ordinary values, but it blocks them for virtual registers live across calls. The emitter reserves `t0`, `t1`, and `t2` as internal scratch registers, so those registers are not part of `ALLOCATABLE_REGS` and are never assigned to `VirtualReg` values. The `s` registers are callee-saved, and the frame pass saves/restores only the `s` registers actually used by a function.

`regalloc.rs` keeps explicit ABI register sets:

1. `CALLER_SAVED_REGS`: `a0-a7` and `t0-t6`, used to block values live across calls
2. `CALLEE_SAVED_REGS`: `s0-s11`, used to collect `FunctionAllocation::used_callee_saved`
3. `ALLOCATABLE_REGS`: `a0-a7`, `t3-t6`, and `s0-s11`, used as the greedy coloring candidates

Spilled virtual registers are not assigned stack slots by the allocator itself. Instead, `frame.rs` assigns ordinary spilled virtual registers a stack slot, and `emit.rs` loads from or stores to that slot with `sp`-relative addressing when the offset fits, using scratch registers only when the concrete instruction requires materializing an address or value. Spilled immediates, labels, and stack-object addresses are rematerialized at their use sites instead of receiving stack slots; their pure defining instructions are skipped when the value is not assigned a physical register.

## 5. Frame Layout

`FrameInfo` records:

1. total frame size
2. outgoing stack-argument area
3. optional saved `ra` slot
4. stack slots for source objects
5. stack slots for spilled virtual registers
6. stack slots for used callee-saved registers

The optimizer prunes `Function::objects` entries that no remaining IR instruction references. Frame layout therefore assigns stack slots to the source objects still listed on the function instead of repeating object-liveness filtering in the backend.

Function parameters are moved from ABI locations (`a0-a7` or caller stack slots) into their allocated virtual-register location before the body blocks execute.

## 6. Emission

The emitter receives both the IR and the allocation result.

Instruction selection is still deliberately simple, but it prefers allocated physical registers and immediate RISC-V forms when they are available:

1. `Operand::Reg(vreg)` uses the physical register from `RegLocation::Phys` directly
2. immediate operands, spilled operands, and spilled results use a scratch register only when a concrete RISC-V instruction needs a register
3. source objects address stack slots directly
4. global loads and stores materialize the label address before `lw` / `sw`
5. calls marshal arguments into `a0-a7` or the outgoing argument area
6. `Phi` instructions become copies inserted on predecessor `jump` edges before final assembly is emitted
7. `Inst::Zero` emits a small loop that stores `zero` across the requested byte range instead of expanding into one store per word in IR or assembly
8. block terminators (`Branch`, `Jump`, and `Ret`) are emitted after the ordinary instruction list for each block

Operand loading accepts either a required destination register or no destination. Required destinations are used for ABI-fixed locations such as call arguments and return values. Without a required destination, allocated physical registers are reused directly, spilled values and nonzero immediates use scratch registers, and integer zero can be represented by the architectural `zero` register.

`Phi` lowering treats all copies on the same predecessor-to-successor edge as a parallel assignment. The scheduler works after register allocation, so it checks concrete physical-register and spill locations rather than only virtual-register names. A copy whose destination physical register is not used as a source by another pending edge copy can be emitted immediately. If every remaining copy participates in a cycle, such as a physical-register swap, the emitter first saves one source register in `t0`, `t1`, or `t2`, then continues scheduling the now-acyclic copies. Any scratch register holding a cycle value is passed as preserved to operand loads, stack loads, and stack stores so spill-address materialization cannot clobber it.

Binary instruction selection uses RISC-V immediate instructions before falling back to materializing an operand in a register. `add`, `and`, `or`, and `xor` with either operand as a signed 12-bit immediate emit `addi`, `andi`, `ori`, or `xori`. Logical and arithmetic shifts with a right-hand shift amount in the RV32 `0..31` range emit `slli`, `srli`, or `srai`. Multiplication by a positive or negative power-of-two immediate emits `slli` plus an optional negation; other small constant multiplications use a canonical signed digit expansion and emit a compact scratch-accumulated shift/add/sub sequence that writes the final result directly to the destination register instead of using hardware `mul`. If the CSD expansion would need more than two terms, the emitter materializes the constant and emits `mul`. Signed division and remainder by nonzero immediates avoid hardware `div` / `rem`: powers of two use the sign-bias shift sequence, while other divisors use a magic multiplier with `mulh`, correction adds/subtracts, and an arithmetic shift. Remainder reconstructs `quotient * divisor` through the same constant-multiply lowering and subtracts it from the original dividend. When the quotient or product temporary would overwrite the dividend, the emitter falls back to scratch registers; otherwise it reuses the destination register. Non-immediate-capable operations without a constant operand keep the register-register lowering path.

Branch instruction selection preserves truthy branches as `bnez`, and lowers IR comparison branches directly to RISC-V register-register branches: `beq`, `bne`, `blt`, or `bge`, swapping operands for `>` and `<=` when needed.

Function emission is split into two steps. First, `emit_block` lowers each IR basic block into an `AsmBlock` without knowing the final fallthrough context, emitting ordinary instructions first and then the block terminator. Then `layout_function_body` appends the blocks and the epilogue in order, performs fallthrough-aware branch cleanup, and inserts labels into a flat instruction stream.

The fallthrough cleanup handles two local layout patterns. An unconditional `j` whose target is one of the immediately following labels before the next instruction-bearing segment is removed. A conditional branch followed by an unconditional `j` is inverted when the conditional branch's original target is the next fallthrough label; for example, `bnez cond, then; j else; then:` becomes `beqz cond, else; then:`. The rewrite scans blocks from back to front, so deleting a later jump exposes label-only fallthroughs before earlier jumps are checked. Empty labels remain in the final stream; they are zero-size markers and do not affect runtime performance.

After layout, the backend relaxes intra-function jumps that exceed the concrete RISC-V displacement range. Far conditional branches are inverted to skip over a `j target`, so the remaining conditional branch only reaches a nearby label. Far unconditional jumps expand to `la t0, target` followed by `jr t0`. `call` instructions are emitted as the RISC-V `call` pseudo-instruction and are left for the assembler/linker to expand or relax; the backend only treats them as 8-byte instructions when estimating offsets for nearby branch and jump relaxation.

The public `generate_riscv_program` path then runs a peephole cleanup over the emitted assembly. It removes no-op self copies and zero-immediate self operations such as `mv r, r`, `addi r, r, 0`, `ori r, r, 0`, `xori r, r, 0`, and shift-by-zero self operations. Equivalent non-self forms become `mv`, and register-register operations with `zero` that simply copy the other operand are simplified the same way. The raw emitter remains simple and may still produce these instructions; keeping the cleanup as a separate pass makes later assembly-level rules easy to add.

Memory addressing in `emit.rs` is split into two explicit steps. `lower_address` converts an IR `Address` into an `AddressOperand` of the form `imm(base)`: stack objects and spilled bases become `sp`-relative offsets, physical pointer bases keep their allocated register, and globals materialize their label address into a register. It then calls `ensure_imm_i12`, which checks whether `imm` fits the signed 12-bit immediate accepted by RISC-V `lw` and `sw`; if it does not, the emitter uses `li` and `add` to materialize the full address in a scratch register and returns `0(materialized)`. Stack-slot loads and stores use `ensure_imm_i12` directly by starting from `offset(sp)`.

Zero-fill emission lowers the destination address once, keeps the lowered `imm(base)` offset on the store instruction, and advances a scratch copy of the base register word by word:

1. lower the IR `Address` through `lower_address`
2. copy the lowered base register into a scratch cursor
3. compute the end cursor by adding `size`
4. repeatedly emit `sw zero, imm(cursor)` and increment `cursor` by 4
5. branch until the cursor reaches the end cursor

Each zero-fill loop gets a function-local label of the form `{block_label}_zero.{index}`. The index comes from `FunctionEmitter`, so label generation does not depend on the instruction's position within a block.

The semantic initializer pass only produces byte counts that correspond to whole scalar or aggregate object sizes, so the backend currently assumes word-sized zero stores for these ranges.

Scratch registers are chosen from `t0`, `t1`, and `t2`. They are used for:

1. materializing immediate operands
2. loading spilled virtual registers from stack slots before an instruction
3. holding an instruction result before storing it back to a spill slot
4. materializing stack or memory addresses when an offset cannot fit in a RISC-V signed 12-bit load/store immediate
5. materializing global addresses for stores when the source value must be preserved
6. temporary values needed by call argument moves, stack arguments, and phi-edge copies
7. loop pointers and bounds for `Inst::Zero`

Because `t0-t2` are reserved for the emitter, a scratch register cannot overlap an allocated source operand. Scratch selection therefore only needs to avoid other scratch registers currently in use, plus any explicitly preserved scratch/source registers passed to an address helper. For example, storing a value while materializing a large stack offset passes the value register as preserved so the address helper cannot reuse and clobber it.

The emitter still makes local scratch choices such as using different scratch registers for two immediate or spilled operands in the same binary instruction. For example, a binary operation whose lhs and rhs are already allocated to physical registers emits the binary instruction using those registers directly instead of first moving lhs to `t0` and rhs to `t1`.

Binary instruction emission separates instruction selection from operand loading:

1. choose the destination physical register, using the allocated destination register when available or a scratch register for spilled destinations
2. try immediate-capable RISC-V forms before loading both operands into registers
3. choose concrete lhs and rhs registers for the fallback register-register instruction
4. reuse allocated operand registers directly
5. assign nonzero immediate or spilled operands to scratch registers distinct from the destination register and from each other
6. load operands into those chosen registers
7. emit the binary instruction and write the result back to the destination virtual-register location

This ordering avoids clobbering a still-needed source operand when the destination virtual register shares the same physical register as one operand. For example, unary negation lowers to `0 - value`; if the destination and `value` both live in `a0`, the emitter uses the architectural zero register and emits `sub a0, zero, a0` rather than `sub a0, a0, a0`.

This keeps the backend correct and leaves room for extending the peephole pass with more redundant moves or no-op instruction patterns.
