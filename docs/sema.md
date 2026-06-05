# Semantic Analysis Design

## 1. Scope

This document describes the current semantic-analysis implementation under `src/sema`.

Covered here:

1. semantic AST construction
2. semantic node structure
3. semantic type system
4. symbol-table design
5. analyzer behavior

## 2. Entry Flow

Current semantic-analysis flow:

```text
frontend::ast::CompUnit
-> sema::analyze::analyze_comp_unit
-> (sema::ast::CompUnit, Analysis) or SemanticError
```

Public analysis entry:

```rust
let (root, analysis) = analyze_comp_unit(&unit)?;
let symbols = &analysis.symbols;
```

`Analyzer` receives the frontend AST directly. It constructs the semantic tree while analyzing declarations, expressions, types, and initializers. The result keeps the semantic tree plus the resolved symbol table and `NodeId`-keyed attributes that later passes can reuse.

## 3. Source Layout

```text
src/sema/
├── ast.rs
├── analyze.rs
├── error.rs
├── mod.rs
├── symbol.rs
├── tests.rs
└── types.rs
```

Responsibilities:

1. `ast.rs`: semantic tree node definitions
2. `types.rs`: semantic type system
3. `symbol.rs`: symbol and scope management
4. `analyze.rs`: main analyzer
5. `error.rs`: semantic diagnostics

## 4. Semantic AST Construction

File:

`src/sema/ast.rs`

Analysis converts `frontend::ast::CompUnit` into a semantic `CompUnit`.

Why the semantic tree exists:

1. declarations become one node per declared symbol
2. blocks and translation units become plain `Vec` containers instead of declaration-group syntax nodes
3. the analyzer sees a smaller, analysis-oriented shape than the syntax AST

Entry point:

```rust
let (root, analysis) = analyze_comp_unit(&unit)?;
```

Important semantic node types:

1. `CompUnit` and `CompUnitItem`
2. `Decl`
3. `FuncDecl`
4. `FuncDef`
5. `Block` and `BlockItem`
6. `Stmt` and `StmtKind`
7. `IfStmt`
8. `WhileStmt`
9. `Expr` and `ExprKind`
10. `UnaryExpr`
11. `BinaryExpr`
12. `CallExpr`
13. `IndexExpr`
14. `InitVal` and `InitItem`

Semantic declaration shape:

1. semantic nodes carry a stable `NodeId` plus source `span`
2. `Decl` stores a semantic `Var { id, ty, name, span }` plus an optional analyzed `InitVal`
3. function signatures are stored in `FuncDecl`, and `FuncDef` stores `decl: FuncDecl` plus its body
4. function parameters are stored as `Vec<Var>` inside `FuncDecl`
5. analysis converts frontend `BType + Declarator` directly into resolved semantic `Type`
6. empty statements normalize to `StmtKind::Nop`
7. missing `else` branches normalize to `StmtKind::Nop` wrapped in a `Stmt`, so `IfStmt` always has both branches structurally present
8. `InitVal` is a flat list of `InitItem::Expr(expr)` and `InitItem::Zero(byte_count)` entries after shape completion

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
2. `ArrayLength::Const(u64)` after semantic checking resolves the declaration type

Important details:

1. const-ness is tracked in semantic `Type`
2. arrays are treated as inherently non-assignable containers
3. array element const-ness is represented by the element type
4. implicit-conversion checks ignore const qualification where appropriate
5. the analyzer validates where an omitted array length is legal
6. the analyzer converts an outermost omitted array length in parameter position into pointer type decay
7. all remaining omitted array lengths are rejected, so array definitions must spell every dimension length
8. all accepted array lengths are resolved to `u64` during analysis
9. `Type::size()` returns the byte size for fully sized types and `None` for unsized array forms

Representative helpers:

1. `Type::from_btype`
2. `Type::int`
3. `Type::bool`
4. `Type::void`
5. `Type::is_scalar`
6. `Type::is_void`
7. `Type::is_const`
8. `Type::can_implicitly_convert_to`
9. `Type::size`

## 6. Symbol Table

File:

`src/sema/symbol.rs`

The symbol table is built incrementally while analysis runs.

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

There is no separate collect-then-analyze pipeline right now. `Analyzer` declares symbols while constructing and walking the semantic tree.

## 7. Analyzer

File:

`src/sema/analyze.rs`

`Analyzer` is the main semantic-analysis pass.

Responsibilities:

1. declare function prototypes, function definitions, variables, constants, and parameters
2. manage scope entry and exit
3. resolve identifiers
4. check expression typing
5. parse integer literals into `i64` values and reject out-of-range literals
6. validate implicit conversions
7. validate assignment legality
8. validate call shape
9. validate indexing
10. validate pointer dereference
11. validate `break`, `continue`, and `return`
12. resolve array-length expressions into constant sizes before symbols are stored
13. analyze declaration initializer values

Initializer checking:

1. array initializers must use braced initializer lists
2. scalar initializers must be plain expressions, so `int x = {1};` is rejected
3. arrays use C-style recursive initializer consumption for nested arrays
4. omitted array elements are completed during semantic analysis as `InitItem::Zero(byte_count)`
5. excess initializer elements are rejected during semantic analysis
6. functions cannot have initializer values
7. array definitions must provide every dimension length; omitted array lengths are valid only where parameter decay is explicitly permitted
8. all semantic initializer values are represented as a flat list of `InitItem::Expr` and `InitItem::Zero`

### 7.1 Attributes

Expression nodes synthesize:

```rust
Attributes {
    ty: Type,
    is_lvalue: bool,
    value: Option<i64>,
}
```

`Analyzer::analyze_expr` returns the semantic `Expr` node and records its `Attributes` immediately in the analyzer's `NodeId` table. Statement and item traversal use explicit recursive helper methods such as `analyze_stmt` and `analyze_block`.

`value` is present when the analyzer knows the expression's resulting value at compile time. This includes integer and boolean literals, unary and binary combinations of foldable expressions, references to `const` symbols whose initializer was already folded, and assignment or comma expressions whose resulting right-hand side value is known. `value` is about the expression result, not purity: an expression may still have side effects that later lowering must preserve before using the constant result. Integer literal values are parsed here from the semantic `IntLiteral(String)` text. The analyzer recognizes decimal, octal, and hexadecimal spelling, stores the parsed `i64` in `Attributes::value`, and reports `InvalidIntegerLiteral` if a lexically valid literal is outside the `i64` range.

Each semantic node carries a stable `NodeId` assigned during analysis. `Span` remains for diagnostics, while later passes use `NodeId` to associate semantic results with AST nodes.

`Analysis` stores synthesized semantic results in one map keyed by `NodeId`:

```rust
Analysis {
    symbols: SymbolTable,
    attributes: HashMap<NodeId, Attributes>,
}
```

Later passes can call `analysis.expr_attributes(expr)` and `analysis.init_attributes(init)` to retrieve the attributes produced during semantic analysis instead of recalculating facts such as constant values.

For declaration and function type reuse, `Analysis` also exposes:

1. `analysis.resolved_decl_type(decl)`
2. `analysis.resolved_var_type(var)`
3. `analysis.resolved_function_type(func_decl)`

These read directly from the same `NodeId`-keyed attribute table instead of maintaining separate side caches or wrapper accessors for each node category.

Function declarations may appear before definitions, and a declaration may be left without a definition so later linking can resolve the symbol. Repeated declarations are accepted when the resolved function type matches. A definition must match any earlier declaration, and duplicate definitions are rejected.

### 7.2 Assignment Model

Assignment checking currently uses:

1. the left-hand side must be an lvalue
2. the left-hand side type must not be const
3. the right-hand side must be implicitly assignable to the left-hand side type

Result behavior:

1. assignment expressions are lvalues
2. assignment expressions inherit the right-hand side constant value when it is known
3. comma expressions inherit the right-hand side `Attributes`, including constant value

### 7.3 Address-Of

Unary `&` is checked as address-of:

1. the operand must be an lvalue
2. the result type is `Type::Pointer` to the operand type
3. the result is not an lvalue
4. address-of does not produce a foldable compile-time value

### 7.4 Pointer Dereference

Unary `*` is checked as pointer dereference:

1. the operand must have `Type::Pointer`
2. the result type is the pointer's pointee type
3. the result is an lvalue, so forms such as `*values = 2` are assignable when the pointee type is mutable
4. dereference does not produce a foldable compile-time value

### 7.5 Array Length Resolution

Array lengths are analyzed during type construction:

1. the analyzer builds and attributes each length expression while constructing the semantic `Type`
2. the analyzer requires each length expression to be scalar and foldable
3. folded `const` symbols may be used in length expressions
4. negative results are rejected
5. successful lengths are stored as `ArrayLength::Const(u64)`
6. the semantic tree and symbol table both store the resolved type, so later passes no longer deal with length expressions

## 8. Traversal Style

The semantic layer no longer uses a shared visitor abstraction.

Instead:

1. `Analyzer` builds a typed semantic tree with explicit `CompUnit`, `Stmt`, `Expr`, and `InitVal` nodes
2. `Analyzer` performs hand-written recursive traversal in `analyze.rs`
3. the IR generator mirrors that style with its own explicit recursive lowering helpers

This keeps traversal logic close to the pass-specific state changes:

1. scope entry and exit
2. loop-depth tracking
3. return-type checking
4. short-circuit and control-flow-aware IR construction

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
9. invalid integer literal
10. not callable
11. argument count mismatch
12. invalid index base
13. break outside loop
14. continue outside loop
15. missing return value
16. unexpected return value

## 10. Tests

Primary semantic tests live in:

`src/sema/tests.rs`

They currently cover:

1. symbol-table construction
2. semantic tree shape
3. duplicate declarations
4. shadowing
5. undefined names
6. recursive calls
7. control-flow legality
8. assignment legality
9. call shape mismatches
10. return type mismatches
11. lvalue propagation through assignment and comma
12. pointer dereference typing and lvalue behavior
13. integer literal parsing for decimal, octal, and hexadecimal values
14. out-of-range integer literal rejection
15. array-length constant folding, const-symbol lengths, and negative-length rejection
16. initializer-list checking for arrays, scalar initializer shape rejection, and excess initializer rejection
