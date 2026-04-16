# Backend Design

## 1. Scope

This document describes the current backend lowering pipeline under `src/backend`.

Covered here:

1. public entry points
2. source layout
3. lowering pipeline
4. lowered IR model
5. frame layout and assembly emission
6. example usage

## 2. Entry Flow

Current backend flow:

```text
koopa::ir::Program
-> backend::generate_lowered_program
-> backend::LoweredProgram
-> backend::generate_riscv_program
-> backend::asm::AsmProgram
-> backend::generate_riscv_text
-> String
```

Public entries:

```rust
let koopa = lab::ir::generate_program_with_analysis(&root, analysis)?;
let lir = lab::backend::generate_lowered_program(&koopa)?;
let asm = lab::backend::generate_riscv_program(&koopa)?;
let text = lab::backend::generate_riscv_text(&koopa)?;
```

Important note:

The backend is intentionally split into two stages:

1. Koopa IR lowers into an abstract lowered IR
2. lowered IR emits concrete RISC-V assembly text

This keeps stack layout, spill slots, and ABI details out of the first lowering step.

An end-to-end demo that prints generated RISC-V assembly lives in:

`examples/codegen.rs`

You can run it with:

```bash
cargo run --example codegen
```

## 3. Source Layout

```text
src/backend/
├── asm.rs
├── emit.rs
├── error.rs
├── frame.rs
├── lir.rs
├── lower.rs
├── mod.rs
└── tests.rs
```

Responsibilities:

1. `lir.rs`: lowered IR data model
2. `lower.rs`: Koopa IR to lowered IR lowering
3. `frame.rs`: stack-frame layout for the emitter
4. `emit.rs`: lowered IR to concrete RISC-V assembly
5. `asm.rs`: printable assembly representation
6. `error.rs`: backend error type
7. `tests.rs`: integration-oriented backend checks

## 4. Lowered IR Model

The lowered IR is still more abstract than final assembly, but it is now shaped around explicit values, explicit address materialization, and stack objects.

Core entities:

1. `VirtualReg`: value identifier in lowered IR
2. `Object`: stack object with a unique per-function `name` and `size`
3. `LoweredBlock.label: String`: lowered assembly label for a CFG block

Representative lowered IR types:

```rust
struct LoweredFunction {
    label: String,
    params: Vec<VirtualReg>,
    objects: Vec<Object>,
    blocks: Vec<LoweredBlock>,
}

enum Operand {
    Reg(VirtualReg),
    Imm(i32),
}

struct Mem {
    base: VirtualReg,
    offset: i32,
}

enum Address {
    Mem(Mem),
    Object(Object),
}

enum LoadSource {
    Imm(i32),
    Address(Address),
    Label(String),
}
```

Current lowered instructions:

1. `Load { dst, src }`
2. `AddrOf { dst, src }`
3. `Store { dst, src }`
4. `Binary { op, dst, lhs, rhs }`
5. `Branch { cond, then_bb, else_bb }`
6. `Jump { target }`
7. `Call { dst, callee, args }`
8. `Ret { value }`

Important distinctions:

1. `Operand` is only for ordinary value operands
2. `Address` is only for places that can be addressed in memory
3. `LoadSource::Imm` and `LoadSource::Label` materialize immediates and global labels into registers through `Load`
4. `AddrOf` materializes an `Object` address into a register without conflating that with a memory read
5. control-flow targets are already lowered into textual labels, so the emitter no longer depends on Koopa basic-block handles

## 5. Koopa To Lowered IR

File:

`src/backend/lower.rs`

High-level strategy:

1. keep global objects as named symbols
2. assign each Koopa function argument a `VirtualReg`
3. assign each Koopa `alloc` an `Object`
4. assign each value-producing Koopa instruction a `VirtualReg`
5. lower each Koopa CFG block name into a concrete assembly label string

The lowering state keeps one local `Value -> ValueRepr` map instead of separate tables for parameters, temporaries, and stack objects. Each lowered value is represented as exactly one of:

1. `Imm(i32)`
2. `Reg(VirtualReg)`
3. `Object(Object)`
4. `Label(String)`

Representative mappings:

1. `alloc` -> append an `Object` into `LoweredFunction.objects`
2. `load` -> lowered `Load`
3. `store` -> lowered `Store`
4. `get_ptr` / `get_elem_ptr` -> lowered `Binary(Add)` plus optional scaled index
5. Koopa `branch` / `jump` -> lowered `Branch` / `Jump`
6. Koopa `call` / `ret` stay as `Call` / `Ret`

Current block-label behavior:

1. the function symbol keeps the Koopa function name without the leading `@`
2. each basic block label lowers to `.L<function>_<block>`
3. the block part uses the Koopa basic-block name without the leading `%` or `@`

Current addressing behavior:

1. global values materialize through `LoadSource::Label`
2. immediates may be materialized through `LoadSource::Imm`
3. stack object values are read or written through `Address::Object`
4. stack object addresses materialize through `AddrOf`
5. indirect memory accesses use `Address::Mem { base, offset }`

This keeps the distinction between "address-producing thing" and "plain value operand" explicit during lowering.

## 6. Assembly Emission

File:

`src/backend/emit.rs`

The emitter is responsible for the concrete target details the lowered IR intentionally omits:

1. stack-frame construction
2. virtual-register spill slots
3. stack-object slots
4. RISC-V calling convention
5. final assembly instruction selection

Current emission model:

1. every `VirtualReg` gets a spill slot
2. every `Object` gets a stack slot
3. function arguments are read from `a0-a7` or caller stack slots
4. call arguments are written to `a0-a7` or the outgoing stack-argument area
5. return values flow through `a0`

Instruction selection today is semantic rather than one-to-one:

1. `LoadSource::Imm` emits `li`
2. `LoadSource::Label` emits `la`
3. `AddrOf` emits stack-address calculation for an `Object`
4. `Address::Object` inside `Load` or `Store` reads or writes the object slot directly
5. `Address::Mem` emits address calculation plus `lw` or `sw`
6. `Binary` maps onto the current supported arithmetic and comparison instruction sequences

This is still a pre-register-allocation backend, so many lowered operations expand into multiple concrete assembly instructions.

## 7. Frame Layout

File:

`src/backend/frame.rs`

`FrameInfo` currently records:

1. total frame size
2. outgoing call-argument area
3. optional saved `ra` slot
4. stack slots for `Object`
5. spill slots for `VirtualReg`

Practical consequence:

The current backend can already emit working assembly, while leaving room for a later pass that maps `VirtualReg` onto physical registers instead of spilling all of them.

## 8. Tests

Primary backend tests live in:

`src/backend/tests.rs`

Current tests cover:

1. basic assembly emission
2. control-flow labels and branching
3. calls and saved return address
4. globals and indexed access
5. lowered IR preservation of basic-block structure
6. lowered IR tracking of stack objects
7. separation between address materialization (`AddrOf`) and memory reads (`Load`)
