# Semantic Analysis Design

## 1. Scope

This document describes the current semantic-analysis implementation under `src/sema`.

Covered here:

1. semantic lowering
2. semantic node structure
3. semantic type system
4. symbol-table design
5. checker behavior
6. visitor usage inside semantic analysis

## 2. Entry Flow

Current semantic-analysis flow:

```text
frontend::ast::CompUnit
-> sema::ast::lower_comp_unit
-> sema::ast::Node
-> sema::check::Checker
-> SymbolTable or SemanticError
```

Public convenience entry:

```rust
let symbols = analyze_comp_unit(&unit)?;
```

This lowers the frontend AST and runs `Checker` over the lowered semantic tree.

## 3. Source Layout

```text
src/sema/
├── ast.rs
├── check.rs
├── error.rs
├── mod.rs
├── symbol.rs
├── tests.rs
├── types.rs
└── visitor.rs
```

Responsibilities:

1. `ast.rs`: lowered semantic tree and lowering entry
2. `types.rs`: semantic type system
3. `symbol.rs`: symbol and scope management
4. `check.rs`: main checker
5. `error.rs`: semantic diagnostics
6. `visitor.rs`: shared semantic-tree traversal helper

## 4. Semantic Lowering

File:

`src/sema/ast.rs`

Lowering converts `frontend::ast::CompUnit` into a single semantic `Node`.

Why the lowered tree exists:

1. declarations become one node per declared symbol
2. blocks and translation units become `Seq` chains
3. the checker sees a smaller, checker-oriented shape than the syntax AST

Entry point:

```rust
let root: Node = lower_comp_unit(&unit);
```

Important node kinds:

1. `Seq`
2. `FuncDef`
3. `Decl`
4. `Block`
5. `If`
6. `While`
7. `Return`
8. `Identifier`
9. `IntLiteral`
10. `BoolLiteral`
11. `Unary`
12. `Binary`
13. `Call`
14. `Index`

Lowered declaration shape:

1. `Decl` stores a semantic `Var { ty, name, span }` plus the lowered initializer.
2. Function parameters are also stored as `Vec<Var>` inside `FuncDef`.
3. Lowering converts frontend `BType + Declarator` directly into semantic `Type`.

`Node::iter()` and `seq_iter(...)` are helpers for flattening `Seq` chains when simple iteration is more convenient than visitor-based traversal.

## 5. Semantic Types

File:

`src/sema/types.rs`

Current semantic type forms:

1. `Type::BType { kind, is_const }`
2. `Type::Pointer(Box<Type>)`
3. `Type::Array { element, length }`
4. `Type::Function(FunctionType)`

Current array-length states:

1. `ArrayLength::Omitted` for syntax like `[]` that has not yet been validated semantically
2. `ArrayLength::Expr(Box<Node>)` during lowered semantic AST construction
3. `ArrayLength::Const(u64)` after semantic checking resolves the declaration type

Important details:

1. const-ness is tracked in semantic `Type`
2. arrays are treated as inherently non-assignable containers
3. array element const-ness is represented by the element type
4. implicit-conversion checks ignore const qualification where appropriate
5. lowering preserves omitted array lengths instead of deciding immediately whether they mean a pointer
6. the checker is responsible for validating where `ArrayLength::Omitted` is legal
7. the checker converts an outermost omitted array length in parameter position into pointer type decay
8. all remaining array lengths are resolved to `u64` during checking

Representative helpers:

1. `Type::from_btype`
2. `Type::int`
3. `Type::bool`
4. `Type::void`
5. `Type::is_scalar`
6. `Type::is_void`
7. `Type::is_const`
8. `Type::can_implicitly_convert_to`

## 6. Symbol Table

File:

`src/sema/symbol.rs`

The symbol table is built incrementally while checking.

A symbol records:

1. name
2. symbol kind
3. semantic type
4. scope id
5. storage class
6. source span

Current symbol kinds:

1. variable
2. constant
3. function
4. parameter

Current scope kinds:

1. global
2. function
3. block

Design choice:

There is no separate collect-then-check pipeline right now. `Checker` declares symbols while walking the lowered tree.

## 7. Checker

File:

`src/sema/check.rs`

`Checker` is the main semantic-analysis pass.

Responsibilities:

1. declare functions, variables, constants, and parameters
2. manage scope entry and exit
3. resolve identifiers
4. check expression typing
5. validate implicit conversions
6. validate assignment legality
7. validate call shape
8. validate indexing
9. validate `break`, `continue`, and `return`
10. resolve array-length expressions into constant sizes before symbols are stored

### 7.1 NodeValue

Expression nodes synthesize:

```rust
NodeValue {
    ty: Type,
    is_lvalue: bool,
    value: Option<i64>,
}
```

`Checker::visit` returns `Option<NodeValue>`:

1. `Some(NodeValue)` for expression nodes
2. `None` for declarations, statements, blocks, and functions

`value` is only present for pure constant expressions that the checker can fold locally, such as integer and boolean literals plus unary and binary combinations of other foldable expressions.

### 7.2 Assignment Model

Assignment checking currently uses:

1. the left-hand side must be an lvalue
2. the left-hand side type must not be const
3. the right-hand side must be implicitly assignable to the left-hand side type

Result behavior:

1. assignment expressions are lvalues
2. comma expressions inherit the right-hand side `NodeValue`

### 7.3 Array Length Resolution

Array lengths are checked during declaration processing:

1. lowered types may still contain `ArrayLength::Expr`
2. the checker requires each length expression to be scalar and foldable
3. negative results are rejected
4. successful lengths are rewritten to `ArrayLength::Const(u64)`
5. the symbol table stores the resolved type, so later passes no longer need to deal with length expressions

## 8. Visitor Layer

File:

`src/sema/visitor.rs`

The visitor API is intentionally minimal:

1. one `visit(&Node)` entry
2. one `default_visit` helper
3. caller-selected output type

The main current visitor client is `Checker`.

See also:

`docs/visitor.md`

## 9. Diagnostics

File:

`src/sema/error.rs`

Current semantic error groups include:

1. duplicate symbol
2. undefined symbol
3. invalid assignment target
4. assign to immutable
5. invalid unary operand
6. invalid binary operands
7. type mismatch
8. invalid array length
9. not callable
10. argument count mismatch
11. invalid index base
12. break outside loop
13. continue outside loop
14. missing return value
15. unexpected return value

## 10. Tests

Primary semantic tests live in:

`src/sema/tests.rs`

They currently cover:

1. symbol-table construction
2. lowered semantic tree shape
3. duplicate declarations
4. shadowing
5. undefined names
6. recursive calls
7. control-flow legality
8. assignment legality
9. call shape mismatches
10. return type mismatches
11. lvalue propagation through assignment and comma
12. array-length constant folding and negative-length rejection
