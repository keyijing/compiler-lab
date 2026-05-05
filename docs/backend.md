# Backend Design

## 1. Scope

The backend consumes the unified `ir::Program`, allocates physical registers, lays out the stack frame, and emits RISC-V assembly text.

## 2. Entry Flow

```text
ir::Program
-> backend::generate_allocated_program
-> backend::AllocatedProgram
-> backend::generate_riscv_program
-> backend::asm::AsmProgram
-> backend::generate_riscv_text
```

Public entries:

```rust
let program = lab::ir::generate_program_with_analysis(&root, analysis)?;
let allocation = lab::backend::generate_allocated_program(&program)?;
let asm = lab::backend::generate_riscv_program(&program)?;
let text = lab::backend::generate_riscv_text(&program)?;
```

## 3. Source Layout

```text
src/backend/
├── asm.rs
├── emit.rs
├── error.rs
├── frame.rs
├── lower.rs
├── mod.rs
├── regalloc.rs
└── tests.rs
```

Responsibilities:

1. `regalloc.rs`: data-flow liveness, interference graph construction, and physical register assignment
2. `frame.rs`: stack-frame layout for source objects, spills, saved registers, return address, and outgoing arguments
3. `emit.rs`: allocated IR to concrete RISC-V assembly
4. `asm.rs`: printable assembly representation
5. `lower.rs`: public orchestration functions

## 4. Register Allocation

The backend performs register allocation before assembly emission.

Current strategy:

1. compute block `use` / `def`
2. solve backward liveness over the CFG
3. treat `Phi` incoming operands as edge uses from predecessor blocks
4. build an interference graph from live-before and live-after sets
5. greedily color virtual registers onto `s0` through `s11`
6. spill virtual registers that cannot be colored

The allocator records each virtual register as:

1. `RegLocation::Phys(Reg)`
2. `RegLocation::Spill`

Using callee-saved `s` registers keeps call handling simple: values assigned to physical registers remain valid across calls, and the frame pass saves/restores only the `s` registers actually used by a function.

## 5. Frame Layout

`FrameInfo` records:

1. total frame size
2. outgoing stack-argument area
3. optional saved `ra` slot
4. stack slots for source objects
5. stack slots for spilled virtual registers
6. stack slots for used callee-saved registers

Function parameters are moved from ABI locations (`a0-a7` or caller stack slots) into their allocated virtual-register location before the body blocks execute.

## 6. Emission

The emitter receives both the IR and the allocation result.

Instruction selection is still deliberately simple:

1. operands are read from physical registers or spill slots into scratch registers when needed
2. results are written back to their allocated physical register or spill slot
3. source objects address stack slots directly
4. global loads and stores materialize the label address before `lw` / `sw`
5. calls marshal arguments into `a0-a7` or the outgoing argument area
6. `Phi` instructions become copies inserted on predecessor `jump` edges before final assembly is emitted

This keeps the backend correct and leaves room for a later peephole pass that can remove redundant moves or select immediate RISC-V forms.
