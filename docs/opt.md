# Optimization Design

## 1. Scope

The optimization layer lives under `src/opt` and consumes repository IR from `src/ir`.

`src/ir` is responsible for producing raw IR. `src/opt` is responsible for returning an optimized `Program`:

```rust
let raw = lab::ir::generate_program_with_analysis(&root, analysis)?;
let program = lab::opt::optimize_program(raw);
```

The current optimizer is intentionally conservative CFG cleanup. It preserves the IR data model and does not introduce new instruction forms.

## 2. Source Layout

```text
src/opt/
├── cleanup.rs
├── mod.rs
└── tests.rs
```

Responsibilities:

1. `mod.rs`: public optimization entry exports
2. `cleanup.rs`: CFG cleanup over `ir::Program`
3. `tests.rs`: optimizer behavior tests

## 3. Cleanup Passes

`opt::optimize_program(program) -> Program` currently runs:

1. remove unreachable blocks
2. remove empty blocks that only forward through an unconditional `Jump`
3. remove unreachable blocks again after edge rewriting

Unreachable block removal starts at the first block in each function and follows `Block::successor_labels()`. Blocks not reached from entry are removed. `Phi` incoming entries whose predecessor blocks were removed are also dropped.

Empty block removal handles blocks shaped like:

```text
B:
  jump C
```

The pass rewrites predecessors of `B` to target `C` directly and removes `B`.

The pass is conservative around `Phi` targets. If removing an empty block would place required phi copies on a conditional edge, or would create duplicate phi predecessors, the block is kept. This matches the backend's current expectation that phi copies are emitted on predecessor `Jump` edges.
