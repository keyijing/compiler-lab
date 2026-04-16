# IR Generation Design

## 1. Scope

This document describes the current Koopa IR generation layer under `src/ir`.

Covered here:

1. public entry points
2. source layout
3. lowering pipeline
4. lowering state and symbol binding
5. expression and statement lowering strategy

## 2. Entry Flow

Current IR-generation flow:

```text
frontend::ast::CompUnit
-> sema::ast::normalize_comp_unit
-> sema::ast::CompUnit
-> sema::analyze::analyze_normalized_comp_unit
-> sema::analyze::Analysis
-> ir::generate_program_with_analysis
-> koopa::ir::Program
-> ir::generate_koopa_text
-> String
-> backend::generate_lowered_program
-> backend::generate_riscv_program
-> backend::generate_riscv_text
```

Public entries:

```rust
let root = lab::sema::normalize_comp_unit(&unit);
let analysis = lab::sema::analyze_normalized_comp_unit(&root)?;
let program = lab::ir::generate_program_with_analysis(&root, analysis)?;
let text = lab::ir::generate_koopa_text(&program)?;
```

If a caller already has a normalized semantic tree and matching analysis result, it can lower directly:

```rust
let program = lab::ir::generate_program_with_analysis(&root, analysis)?;
```

Important note:

The IR layer intentionally exposes only the primitive lowering and text-rendering operations. Parsing, normalization, and semantic analysis are composed by the caller before invoking `generate_program_with_analysis(...)`.

## 3. Source Layout

```text
src/ir/
├── error.rs
├── gen.rs
├── mod.rs
└── tests.rs
```

Responsibilities:

1. `mod.rs`: public exports
2. `error.rs`: IR-generation error type
3. `gen.rs`: Koopa IR lowering implementation
4. `tests.rs`: integration-oriented IR checks

## 4. Lowering Model

File:

`src/ir/gen.rs`

The current lowering pass is stateful and emits Koopa IR directly into an in-memory `koopa::ir::Program`.

High-level phases:

1. predeclare all functions so recursive calls can resolve
2. lower global declarations
3. lower function bodies
4. optionally render the final program into Koopa text

This matches the current semantic tree well:

1. the translation unit is already normalized into `Vec<CompUnitItem>`
2. declarations are already split one symbol per `Decl`
3. block bodies are already flattened into `Vec<BlockItem>`
4. expression nodes already distinguish assignment, indexing, calls, and control-flow conditions

## 5. Lowering State

`IrGenerator` keeps explicit mutable lowering state.

Important fields:

1. `program`: target Koopa IR program
2. `globals`: top-level symbol bindings for functions and global storage
3. `analysis`: semantic facts synthesized by semantic analysis
4. `scopes`: nested local bindings for block-scoped lowering
5. `current_function`: active function handle
6. `current_return_type`: active semantic return type
7. `current_bb`: current insertion block
8. `loop_stack`: `break` / `continue` targets

Bindings are intentionally simple:

1. function names map to Koopa `Function`
2. variables and parameters map to storage locations
3. expression lowering has explicit value, place, and callee paths

The lowering result types capture that distinction:

```rust
struct TypedValue {
    ty: Type,
    value: Value,
}

struct TypedPlace {
    ty: Type,
    ptr: Value,
}

struct FunctionCallee {
    signature: FunctionType,
    function: Function,
}
```

This keeps lvalue/rvalue/callee handling local to lowering instead of introducing a separate IR-specific semantic tree.

## 6. Statement Lowering

Current statement support includes:

1. declarations
2. blocks
3. `if`
4. `while`
5. `break`
6. `continue`
7. `return`
8. expression statements

Representative decisions:

1. local variables are lowered to `alloc` plus optional `store`
2. parameters are moved from Koopa function arguments into local stack slots
3. `if` creates `then`, `else`, and `end` blocks
4. `while` creates condition, body, and exit blocks
5. terminated blocks stop further instruction emission by clearing `current_bb`

The current implementation also inserts a fallback return if control can still fall through the end of a function:

1. `void` functions get `ret`
2. non-`void` functions currently get `ret 0`

This is a pragmatic codegen choice, not a proof that the source has a well-formed explicit return on every path.

## 7. Expression Lowering

Current expression support includes:

1. identifiers
2. integer and boolean literals
3. unary `+`, `-`, `!`, and pointer dereference `*`
4. arithmetic and comparison binary operators
5. logical `&&` and `||`
6. assignment
7. comma expressions
8. calls
9. indexing

Important behavior:

1. scalar loads happen lazily when a place must become an rvalue
2. arrays decay to pointers when materialized as rvalues
3. assignments return the left-hand place so chained assignment/lvalue behavior remains possible
4. pointer dereference materializes the operand as a pointer value and returns the pointee as a place
5. short-circuit operators lower through control flow, not eager arithmetic
6. indexing lowers through Koopa `get_ptr` / `get_elem_ptr`, so offset scaling follows the pointee or array-element type instead of an explicit `sizeof(T)` multiply in `src/ir/gen.rs`
7. discarded expression lowering keeps side effects but skips bare identifiers because their values are unused

For global initializers, the lowering pass only accepts expressions whose semantic `Attributes::value` is present. The value is produced during semantic analysis and reused during lowering instead of recalculating constant expressions in the IR layer.

For declarations, parameters, and function signatures, the lowering pass now reads resolved semantic types from `Analysis` instead of running a second local type-resolution pass in `src/ir/gen.rs`.

## 8. Type Mapping

The lowering layer currently maps semantic types to Koopa types as follows:

1. `int` and `bool` both map to `i32`
2. `void` maps to `unit`
3. pointers map to Koopa pointers
4. resolved arrays map to Koopa arrays
5. functions map to Koopa function types

Current expectation:

Array lengths must be resolved before lowering reaches type mapping. IR still validates that array types are fully concrete, but semantic analysis is responsible for rewriting declaration and parameter types into their lowered semantic form first.

## 9. Error Model

File:

`src/ir/error.rs`

`IrError` currently has three categories:

1. `Semantic`
2. `Io`
3. `Lowering`

This lets callers keep one result type across:

1. validation
2. lowering
3. text generation

## 10. Why This Pass Uses Explicit Recursion

Short answer:

The semantic visitor layer has been removed, and explicit recursion remains the right fit for this pass anyway.

Why:

1. IR lowering is not just tree traversal; it is insertion-point management.
2. Many nodes need custom traversal order that depends on freshly created basic blocks.
3. Short-circuit lowering for `&&` and `||` is naturally expressed as explicit control-flow construction, not a default child walk.
4. Statements such as `if`, `while`, `break`, `continue`, and `return` need to mutate `current_bb` and sometimes stop traversal early.
5. Expression lowering uses related APIs for lower-as-value, lower-as-place, and callee lowering.

Why the current explicit-recursion style was chosen:

1. it keeps basic-block construction local and readable
2. it makes early termination and insertion-point switching obvious
3. it matches the current semantic-analysis implementation style

Practical conclusion:

1. for IR emission with control-flow construction, explicit recursive lowering is usually clearer
2. keeping lowering order hand-written makes control-flow-sensitive cases easier to audit

## 11. Future Refinements

Likely next improvements:

1. share more semantic facts such as implicit conversions or control-flow summaries with IR generation
2. support richer global initializers such as aggregates for arrays
3. add an IR validation or pretty-print test layer beyond substring checks
4. hand off the current Koopa `Program` into the backend lowered IR and assembly pipeline described in `docs/backend.md`
