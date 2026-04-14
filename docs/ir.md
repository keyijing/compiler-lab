# IR Generation Design

## 1. Scope

This document describes the current Koopa IR generation layer under `src/ir`.

Covered here:

1. public entry points
2. source layout
3. lowering pipeline
4. lowering state and symbol binding
5. expression and statement lowering strategy
6. visitor tradeoffs for IR generation

## 2. Entry Flow

Current IR-generation flow:

```text
frontend::ast::CompUnit
-> sema::analyze::analyze_comp_unit
-> sema::ast::normalize_comp_unit
-> sema::ast::Node
-> ir::generate_program
-> koopa::ir::Program
-> ir::generate_koopa_text
-> String
```

Public convenience entries:

```rust
let program = lab::ir::generate_program_from_comp_unit(&unit)?;
let text = lab::ir::generate_koopa_text_from_comp_unit(&unit)?;
```

If a caller already has a normalized semantic tree, it can lower directly:

```rust
let root = lab::sema::normalize_comp_unit(&unit);
let program = lab::ir::generate_program(&root)?;
```

Important note:

`generate_program_from_comp_unit(...)` runs semantic analysis first as a validation step, but the current IR generator does not consume `SymbolTable` directly. It reuses the normalized semantic tree plus a small amount of local type-resolution logic mirroring semantic analysis.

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

1. the translation unit is already normalized into a `Seq`
2. declarations are already split one symbol per `Decl`
3. block bodies are already sequence-shaped
4. expression nodes already distinguish assignment, indexing, calls, and control-flow conditions

## 5. Lowering State

`IrGenerator` keeps explicit mutable lowering state.

Important fields:

1. `program`: target Koopa IR program
2. `globals`: top-level symbol bindings for functions and global storage
3. `global_const_values`: scalar constants usable in global initializer folding
4. `scopes`: nested local bindings for block-scoped lowering
5. `current_function`: active function handle
6. `current_return_type`: active semantic return type
7. `current_bb`: current insertion block
8. `loop_stack`: `break` / `continue` targets

Bindings are intentionally simple:

1. function names map to Koopa `Function`
2. variables and parameters map to storage locations
3. expression lowering decides whether a node is currently a place or a value

`ExprValue` captures this distinction:

```rust
struct ExprValue {
    ty: Type,
    value: Option<Value>,
    place: Option<Value>,
    function: Option<Function>,
}
```

This keeps lvalue/rvalue handling local to lowering instead of introducing a separate IR-specific semantic tree.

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
3. unary `+`, `-`, `!`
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
4. short-circuit operators lower through control flow, not eager arithmetic

For global initializers, the lowering pass only accepts foldable constant expressions. This is stricter than general runtime expression lowering because Koopa global initialization is constant-oriented.

## 8. Type Mapping

The lowering layer currently maps semantic types to Koopa types as follows:

1. `int` and `bool` both map to `i32`
2. `void` maps to `unit`
3. pointers map to Koopa pointers
4. resolved arrays map to Koopa arrays
5. functions map to Koopa function types

Current expectation:

Array lengths must already be resolvable to constants before lowering can build a Koopa array type.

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

## 10. Why This Pass Does Not Use `sema::visitor`

Short answer:

Using `sema::visitor::AstVisitor` would make some recursion boilerplate smaller, but it would not make this IR pass meaningfully simpler overall.

Why:

1. IR lowering is not just tree traversal; it is insertion-point management.
2. Many nodes need custom traversal order that depends on freshly created basic blocks.
3. Short-circuit lowering for `&&` and `||` is naturally expressed as explicit control-flow construction, not a default child walk.
4. Statements such as `if`, `while`, `break`, `continue`, and `return` need to mutate `current_bb` and sometimes stop traversal early.
5. Expression lowering often needs two related APIs: lower-as-place and materialize-as-rvalue. A single `visit(&Node) -> Output` shape is a bit tight for that.

What a visitor would help with:

1. mechanical recursion over simple expression forms
2. keeping a uniform pass interface with semantic analysis
3. avoiding a few `match` arms that only recurse

Why the current explicit-recursion style was chosen:

1. it keeps basic-block construction local and readable
2. it makes early termination and insertion-point switching obvious
3. it avoids fighting `default_visit(...)`, whose traversal order is intentionally generic rather than lowering-specific

Practical conclusion:

1. for read-mostly analyses, `AstVisitor` is a good fit
2. for IR emission with control-flow construction, explicit recursive lowering is usually clearer
3. if the IR layer grows additional analysis-only helpers later, those helpers may still be good candidates for `AstVisitor`

## 11. Future Refinements

Likely next improvements:

1. share more resolved semantic facts with IR generation instead of re-resolving types locally
2. support richer global initializers such as aggregates for arrays
3. separate place-lowering and value-lowering APIs more explicitly
4. add an IR validation or pretty-print test layer beyond substring checks
