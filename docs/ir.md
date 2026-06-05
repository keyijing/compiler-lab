# IR Generation Design

## 1. Scope

The project now uses one repository-owned IR under `src/ir`. The IR is the handoff between semantic analysis, data-flow-oriented middle-end work, and the RISC-V backend.

The old split between a high-level external IR and a backend-only IR has been removed.

## 2. Entry Flow

```text
frontend::ast::CompUnit
-> sema::analyze::analyze_comp_unit
-> ir::generate_program_with_analysis
-> ir::Program
-> opt::optimize_program
-> ir::Program
-> backend::generate_allocated_program
-> backend::generate_riscv_program / backend::generate_riscv_text
```

Public entries:

```rust
let (root, analysis) = lab::sema::analyze_comp_unit(&unit)?;
let program = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(program);
let text = lab::ir::generate_ir_text(&program)?;
```

`ir::generate_program_with_analysis` produces raw IR. The `src/ir` module does not run optimization passes itself; callers that want the optimized compiler pipeline should pass the resulting `Program` through `opt::optimize_program`.

## 3. Source Layout

```text
src/ir/
├── core.rs
├── dataflow.rs
├── error.rs
├── format.rs
├── gen.rs
├── mod.rs
└── tests.rs
```

Responsibilities:

1. `core.rs`: IR data model, CFG helpers, and def/use helpers
2. `dataflow.rs`: shared IR-level data-flow worklist engine
3. `gen.rs`: semantic tree to IR lowering
4. `format.rs`: human-readable IR text
5. `error.rs`: IR-generation error type

## 4. IR Model

The IR is intentionally close to RISC-V while staying abstract enough for analysis and optimization.

Core entities:

1. `Program`: globals plus functions
2. `Function`: parameters, source storage objects, and CFG blocks
3. `Block`: label plus ordered instructions and an optional terminator
4. `Inst`: phi, move, load, address materialization, store, zero-fill, binary operation, call
5. `Terminator`: branch, jump, or return
6. `VirtualReg`: value-producing temporary
7. `Object`: source-level storage object

`Terminator::Branch` carries either a truthy single `Operand` or a two-operand comparison condition. Comparison branches preserve source comparison operands in IR so the RISC-V backend can emit register-register conditional branches directly, while comparison expressions used as values still lower through `Inst::Binary` to produce a 0/1 result.

Variables are represented directly by their storage/value carrier:

1. Original source variables and parameter/local storage are `Object` values.
2. Instruction results and compiler-created value temporaries are `VirtualReg` values.
3. `VirtualReg` is strict SSA: each virtual register is defined exactly once, including values defined by `Phi`.

Identity rules:

1. `Object.id` uniquely identifies a source storage object. `Object.name` stores the original source name for readable output and diagnostics, and it may repeat when scopes shadow each other.
2. `VirtualReg`'s numeric id uniquely identifies a virtual register.
3. Globals are uniquely identified by their symbol label string.
4. Basic blocks are uniquely identified by their block label string.

Memory and value operands are also kept distinct:

1. `Operand` is a plain value: virtual register or immediate.
2. `Address` is a memory location: stack object, global, or indirect memory through a virtual register.
3. `LoadSource::Label` materializes a global label address; `LoadSource::Address` reads memory.

That split keeps later passes from guessing whether a value is an address, a loaded scalar, or a source variable slot.

`Inst::Phi` stores its incoming operands as a map from predecessor block label to `Operand`. The map shape makes duplicate predecessor entries impossible in normal construction. Text formatting sorts predecessor labels before printing so IR dumps stay deterministic even though the in-memory representation is a `HashMap`.

## 5. Data-Flow Support

The core IR exposes:

1. `Inst::defs()`
2. `Inst::uses()`
3. `Terminator::uses()`
4. `Block::successor_labels()`
5. `Function::block_labels()`
6. `Function::virtual_regs()`

These helpers are enough to build liveness, reaching definitions, available expressions, and interference graphs without reinterpreting instruction payloads in every pass.

`Phi` is different from ordinary instructions in data-flow analysis and register allocation. Its destination is defined at the start of the block that contains the `Phi`, but each incoming value is conceptually used on the control-flow edge from its `pred` block into the phi block. Analyses such as liveness should account for those uses on predecessor edges instead of treating them as ordinary uses at the top of the phi block.

`ir::analyze_dataflow` is the public data-flow worklist entry. Passes plug in a mutable `DataflowAnalysis` strategy so they can share CFG traversal and convergence while still keeping analysis-specific helper state, such as interned value-number tables, inside the strategy. The worklist engine:

1. build predecessor and successor lists from `Block::successor_labels()`
2. for each queued block, asks the analysis strategy to prepare predecessor and successor edge states
3. lets each strategy merge predecessor states, merge successor states, and update instructions inside the block
4. records the new block and instruction results
5. requeues predecessor and successor blocks when a block boundary result changes

Analysis ownership now lives with the user of the result. Constant propagation owns its constant lattice and forward transfer in `opt/constprop.rs`; value-numbered common subexpression elimination owns pure-value tracking and value interning in `opt/cse.rs`; dead code elimination owns required-instruction marking in `opt/dce.rs`; register allocation owns liveness in `backend/regalloc.rs`. `dataflow.rs` only exposes the common `BlockState`, `FunctionState`, `DataflowAnalysis`, `BlockPosition`, `InstPosition`, and `analyze_dataflow` pieces.

Block-level analysis is keyed by `BlockPosition(block)`, where `block` is the index in `Function::blocks`, and records one analysis-specific state at both the block input and output boundaries. Instruction-level analysis is keyed by `InstPosition(block, inst)`, where `inst` is the index in that block's instruction list. Each position maps to the instruction result type chosen by the analysis strategy.

The constant-propagation pass in `opt/constprop.rs` uses a small lattice:

1. `Unknown`: no reachable definition has established a value yet
2. `Const(i32)`: every reachable definition agrees on the same integer value
3. `NonConst`: reachable definitions disagree or the value comes from memory, address materialization, a call, or an operation that cannot be folded safely

Constants flow forward through `LoadSource::Imm`, foldable binary instructions, and word-sized scalar `Object` stores followed by direct `Object` loads. Function parameters and source objects start as `NonConst`; indirect memory loads, address materialization, calls, and division, remainder, or checked arithmetic that cannot be evaluated safely also become `NonConst`. Indirect stores and calls conservatively invalidate tracked object constants. At joins, equal constants remain constant; conflicting constants become `NonConst`. `Phi` destinations are assigned from the incoming value on each predecessor edge before those edge states are merged at the successor block.

For register allocation, `Phi` needs special treatment because it is lowered as edge copies rather than emitted as a normal instruction. The allocator still treats the `Phi` destination as an SSA definition, and it must preserve the incoming operands on their predecessor edges. Scratch registers are reserved by the backend emitter and are not allocatable virtual-register locations. The backend currently inserts phi copies on predecessor `Jump` edges; conditional edges with required phi copies need edge splitting before emission.

## 6. Lowering Strategy

`src/ir/gen.rs` lowers directly from the semantic tree into this IR.

High-level phases:

1. register function declarations and definitions so recursive and external calls can resolve
2. lower global declarations into global data
3. lower function parameters into incoming virtual registers and source objects
4. lower statements and expressions into CFG blocks, RISC-V-shaped instructions, and explicit terminators

The lowering builder keeps the current basic block as an in-progress `Block`, not just a current block label. `append_bb` starts a new current block and flushes any unterminated current block into the function's block list. `emit_inst` appends directly to the current block, while `emit_terminator` seals the current block and moves it into the function. This keeps block construction local and avoids looking up blocks by label while lowering.

Representative decisions:

Function declarations create callable global bindings but do not produce IR function bodies. Definitions reuse the same signature representation and are lowered in the function-body phase. This keeps calls to declared-only runtime or externally linked functions in the IR as `call @name(...)` without adding a `fun @name` body.

1. scalar variables live in `Object` storage and materialize through explicit `Load`
2. arrays decay to pointer values by materializing object or global addresses
3. unary address-of materializes the address of an lvalue using the same place-address helper as array decay
4. pointer and array indexing lowers to scaled multiply plus add
5. short-circuit `&&` and `||` lower through control flow
6. calls keep argument operands ordered for the backend ABI pass
7. function values materialize as the address of their label, using `LoadSource::Label`
8. constant expression results come from semantic `Analysis` values instead of recomputing or reparsing them during IR generation
9. array initializers arrive from sema as a flat list of `InitItem::Expr` and `InitItem::Zero` entries

When expression lowering finds `Attributes::value`, it still lowers the expression normally so side effects such as assignment, comma-left operands, and calls are preserved. The final `TypedValue` returned to the parent expression is then replaced with the constant immediate. This lets `(x = 1) + 2` store into `x` while returning the immediate result `3`.

Short-circuit expressions used as values always merge through `Phi`. The true and false control-flow arms jump to a common merge block, where `Phi` produces a strict-SSA `VirtualReg` with value `1` or `0`. Assignments and scalar local initializers then store that virtual-register value through the ordinary store path. Array initializers are already shape-completed by semantic analysis: expression items lower to stores or `.word` data, and zero items lower to `Inst::Zero` for locals or `.zero` data for globals.

Control-flow lowering keeps source-shaped block order where practical. For example, `if` lowering creates labels for the then, else, and end blocks up front, emits then before else before end, and leaves cleanup of unreachable end blocks to `src/opt`. `while` lowering lays out the condition, any short-circuit helper blocks, the body, and the end block in that order.

`Inst::Zero { dst, size }` means zero-fill `size` bytes starting at `dst`. It keeps large zero-initialized ranges compact in IR and avoids generating one store per word before backend emission.

`Inst::Move { dst, src }` means the strict-SSA destination register receives the same value as another virtual register. Raw lowering usually produces arithmetic, load, and phi definitions directly; optimization can introduce `Move` while simplifying identity operations such as `add R, 0`. Later value-numbered CSE can propagate equivalent uses and remove redundant copies.

The IR remains typed only where lowering needs semantic type facts. Type checking and integer-literal parsing stay in `src/sema`, while sizes use `Type::size()`, pointer scaling, and final `i64` to IR-immediate range checks are resolved during IR generation.
