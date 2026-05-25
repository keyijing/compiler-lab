# Technical Design

## 1. Scope

This document describes the current implemented frontend, semantic-analysis, IR-generation, optimization, and backend design in this repository.

Implemented:

1. lexical analysis
2. parsing
3. frontend AST construction
4. semantic AST construction during analysis
5. symbol-table construction during analysis
6. type checking and control-flow validation
7. repository-owned IR generation from the semantic tree
8. conservative IR cleanup, constant propagation, local instruction simplification, affine algebraic simplification, value-numbered common-subexpression elimination, loop optimizations, and dead-code elimination
9. physical register allocation and RISC-V assembly text emission

This document is the top-level design overview.

Detailed semantic-analysis design now lives in:

`docs/sema.md`

Detailed IR-generation design now lives in:

`docs/ir.md`

Detailed optimization design now lives in:

`docs/opt.md`

The optimization layer lives under `src/opt`. It currently performs conservative CFG cleanup over `ir::Program`, mem2reg-style scalar object promotion and direct global load forwarding, IR-level constant propagation and folding, branch simplification, local identity-instruction simplification, affine algebraic simplification for expressions shaped like `imm1 * Reg + imm2`, value-numbered common-subexpression elimination for pure IR values, loop-invariant code motion, induction-variable strength reduction, and dead-code elimination.

Detailed backend design now lives in:

`docs/backend.md`

Runnable pipeline demos live in:

`examples/`

## 2. Current Pipeline

```text
Source
-> runtime library declarations are prepended by the CLI
-> Lexer
-> Vec<Token>
-> Parser
-> frontend::ast::CompUnit
-> sema::analyze::analyze_comp_unit
-> (sema::ast::CompUnit, Analysis) or SemanticError
-> ir::generate_program_with_analysis
-> opt::optimize_program
-> ir::generate_ir_text or backend input
-> backend::generate_allocated_program
-> backend::generate_riscv_program / backend::generate_riscv_text
```

`ir::generate_program_with_analysis` returns raw IR. The CLI passes that raw `Program` through `opt::optimize_program(program) -> Program` before either `-ir` formatting or backend emission.

The CLI accepts one output mode flag:

```text
compiler -riscv <input-file> [-o <output-file>]
compiler -perf <input-file> [-o <output-file>]
compiler -ir <input-file> [-o <output-file>]
```

`-riscv` emits RISC-V assembly text. `-perf` currently emits the same RISC-V assembly text as `-riscv`, but is reserved for more optimization-enabled code generation. `-ir` emits the human-readable optimized repository IR. If `-o` is omitted, the selected output is written to stdout.

The analyzer does not mutate the frontend AST. Instead, it builds a semantic tree and returns an `Analysis` containing the resolved symbol table plus per-node attributes for expressions and initializer values.

The CLI compile path prepends declarations for the supported runtime library functions before lexing:

```c
int getint();
int getch();
int getarray(int *values);
void putint(int value);
void putch(int value);
void putarray(int length, int *values);
void starttime();
void stoptime();
```

These declarations are parsed and analyzed like user-written function declarations. If no definition appears in the input, IR generation treats calls to them as external symbols for the linker to resolve.

## 3. Source Layout

```text
examples/
├── codegen.rs
├── ir_gen.rs
├── lexer_tokens.rs
├── normalize_ast.rs
└── parse_ast.rs

src/
├── frontend/
│   ├── ast.rs
│   ├── lexer.rs
│   ├── mod.rs
│   ├── parser.rs
│   └── token.rs
├── sema/
│   ├── ast.rs
│   ├── analyze.rs
│   ├── error.rs
│   ├── mod.rs
│   ├── symbol.rs
│   ├── tests.rs
│   └── types.rs
├── ir/
│   ├── core.rs
│   ├── dataflow.rs
│   ├── error.rs
│   ├── format.rs
│   ├── gen.rs
│   ├── mod.rs
│   └── tests.rs
├── opt/
│   ├── algebraic_simplify.rs
│   ├── cleanup.rs
│   ├── constprop.rs
│   ├── copyprop.rs
│   ├── cse.rs
│   ├── dce.rs
│   ├── induction.rs
│   ├── licm.rs
│   ├── loops.rs
│   ├── mem2reg.rs
│   ├── mod.rs
│   ├── phi.rs
│   ├── pipeline.rs
│   ├── simplify.rs
│   ├── verify.rs
│   └── tests.rs
├── backend/
│   ├── asm.rs
│   ├── emit.rs
│   ├── error.rs
│   ├── frame.rs
│   ├── lower.rs
│   ├── mod.rs
│   ├── regalloc.rs
│   └── tests.rs
├── lib.rs
└── main.rs
```

`examples/codegen.rs` is the shortest end-to-end example for turning source text into RISC-V assembly.

## 4. Frontend

### 4.1 Lexer

Files:

1. `src/frontend/token.rs`
2. `src/frontend/lexer.rs`

Responsibilities:

1. recognize identifiers, keywords, literals, operators, and delimiters
2. skip whitespace and comments
3. attach `Span` to tokens
4. report lexical errors early

### 4.2 Parser

Files:

1. `src/frontend/parser.rs`
2. `src/frontend/ast.rs`

Responsibilities:

1. parse a complete translation unit
2. build a syntax-oriented AST
3. preserve spans
4. keep expression precedence and associativity correct

Important frontend AST types:

1. `CompUnit`
2. `Decl`
3. `FuncDef`
4. `Stmt`
5. `Expr`
6. `BType`
7. `BTypeKind`
8. `Declarator`
9. `InitVal`

`BType` is syntax-level type information only. It is separate from semantic `Type`.

`Declarator` stores an `Ident` plus a flat `Vec<DeclaratorOp>` so pointer prefixes and array suffixes can be preserved without building a recursive syntax tree. Array dimensions stay syntax-level expressions, and omitted lengths are carried forward until semantic checking decides whether they are valid. `InitVal` stores declaration initializer syntax as either an expression or a braced initializer list.

## 5. Semantic Analysis

The semantic layer lives under `src/sema`.

It is split into:

1. semantic AST construction
2. semantic types
3. symbol-table construction
4. expression attribute synthesis
5. initializer attribute synthesis and zero-completion
6. type checking and control-flow checking

Detailed design:

`docs/sema.md`

## 6. Diagnostics

Files:

1. `src/sema/error.rs`
2. `src/frontend/token.rs`
3. `src/ir/error.rs`
4. `src/backend/error.rs`

Diagnostics are structured enums plus span information.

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

IR-generation errors currently wrap:

1. semantic-analysis failures from pre-lowering analysis
2. local lowering errors such as unresolved types or unsupported runtime situations

Backend errors currently wrap:

1. local backend allocation or emission errors
2. formatting failures while rendering assembly text

## 7. Tests

Primary semantic tests live in:

`src/sema/tests.rs`

Primary IR-generation tests live in:

`src/ir/tests.rs`

Primary backend tests live in:

`src/backend/tests.rs`

## 8. Near-Term Extension Points

The current design leaves clear next steps:

1. extend frontend declarators beyond the current array form
2. extend semantic `Type` with more scalar kinds
3. add more optimization passes on top of the unified IR
4. improve register allocation and instruction selection
5. preserve additional semantic facts only when later passes need them

The important separation to keep is:

1. frontend AST stays syntax-oriented
2. semantic AST stays analysis-oriented
3. semantic `Type` stays distinct from syntax `BType`
4. IR lowering consumes semantic `Analysis` facts but does not mutate the semantic tree
5. backend allocation consumes the unified IR and keeps an explicit separation between values (`VirtualReg`) and source objects (`Object`)
6. declaration sizes become concrete during semantic analysis before IR lowering
