# Technical Design for the SysY Compiler Project

## 1. Scope

This document contains the detailed technical design for a course compiler project implemented in Rust. The source language is SysY with a small set of extensions, the central intermediate representation is **Koopa IR**, and the target architecture is **RISC-V**.

The design goal is to keep the implementation realistic for a semester project while still covering the full compiler pipeline: frontend, IR generation, optimization, and backend code generation.

## 2. High-Level Architecture

The compiler is organized into three major layers:

1. Frontend: source text to AST and semantic information.
2. Middle-end: AST to Koopa IR, then Koopa IR optimization.
3. Backend: Koopa IR to RISC-V machine-oriented instructions and final assembly output.

The main pipeline is:

```text
Source
-> Lexing
-> Parsing
-> AST normalization
-> Name resolution and type checking
-> Koopa IR generation
-> Koopa IR optimization
-> RISC-V lowering
-> Register allocation and assembly emission
```

Although the final target is RISC-V machine code, the implementation will emit RISC-V assembly text first. This keeps debugging and grading practical, and the assembly can be assembled and linked into executable machine code by the standard toolchain.

## 3. Why Koopa IR

Koopa IR is selected as the central IR for three reasons:

1. It is already close to the teaching environment used in SysY-related compiler assignments.
2. It avoids spending too much project time on inventing and debugging a custom IR format.
3. It still exposes enough structure for optimization and backend lowering.

Koopa IR will be the only core IR in the middle-end. AST remains the frontend representation, and RISC-V instruction objects remain the backend representation, but no extra general-purpose MIR layer is required.

## 4. Detailed Pass Design

The compiler is split into eight passes.

### Pass 1. Lexical Analysis

Input: source text.

Output: token stream with spans.

Responsibilities:

1. Recognize keywords, identifiers, integer literals, delimiters, and operators.
2. Skip comments and whitespace.
3. Record line and column information for diagnostics.
4. Reject malformed tokens early.

Implementation note:

The lexer should be handwritten. For a course project, this is simpler to debug than introducing a generator, and it gives direct control over source locations.

### Pass 2. Parsing

Input: token stream.

Output: AST.

Responsibilities:

1. Parse declarations, statements, expressions, and function definitions.
2. Respect operator precedence and associativity.
3. Build a syntax-oriented AST that is still close to the source program.

Implementation note:

Recursive descent is a reasonable choice for SysY. Expression parsing can be implemented with precedence climbing or Pratt parsing.

### Pass 3. AST Normalization

Input: raw AST.

Output: normalized AST.

Responsibilities:

1. Desugar surface constructs into a smaller core subset.
2. Normalize initializer forms.
3. Rewrite optional language extensions into existing core structures when possible.

Examples:

1. A `for` loop extension can be rewritten into an initialization statement plus a `while` loop.
2. Compound initializers can be expanded into normalized forms before IR generation.

### Pass 4. Semantic Analysis

Input: normalized AST.

Output: annotated AST or semantic context.

Responsibilities:

1. Build symbol tables for global scope, function scope, and block scope.
2. Resolve identifiers.
3. Check duplicate declarations and undefined references.
4. Check control-flow legality such as `break` and `continue` placement.
5. Perform type checking and implicit conversion validation.

Suggested supported types:

1. Required: `int` and arrays.
2. Extension: `bool`.
3. Optional later extension: `i64` or `float` if the project schedule allows it.

This pass should also prepare semantic metadata required by Koopa IR generation, such as storage class, variable mutability, and function signatures.

### Pass 5. Koopa IR Generation

Input: semantically valid AST.

Output: Koopa IR program.

Responsibilities:

1. Lower expressions and statements into Koopa IR instructions.
2. Materialize control flow using basic blocks and branches.
3. Represent local variables through allocation, load, and store where appropriate.
4. Emit global objects and function definitions in Koopa IR form.

Design choice:

The frontend should not try to preserve complex source-level structure after this point. Once Koopa IR is generated, the rest of the compiler should operate only on Koopa IR plus backend-specific instruction structures.

### Pass 6. Koopa IR Optimization

Input: Koopa IR.

Output: optimized Koopa IR.

Required optimizations:

1. Constant folding.
2. Constant propagation.
3. Dead code elimination.
4. Basic control-flow simplification.

Optional optimizations:

1. Copy propagation.
2. Local common subexpression elimination.
3. Simple block merging and redundant jump removal.

Engineering strategy:

The first backend milestone should compile correct code without relying on heavy optimizations. After correctness is stable, optimization passes can be added one by one and validated by regression tests.

### Pass 7. RISC-V Lowering

Input: optimized Koopa IR.

Output: machine-oriented RISC-V instruction representation.

Responsibilities:

1. Map Koopa IR operations to RISC-V instruction sequences.
2. Lower arithmetic, comparisons, memory access, and branch operations.
3. Lower function calls according to the selected calling convention.
4. Build stack frame information for locals, spilled temporaries, and saved registers.

The internal output of this pass should be a backend instruction list rather than raw assembly strings. That keeps register allocation and final emission much cleaner.

### Pass 8. Register Allocation and Code Emission

Input: machine-oriented RISC-V instruction representation.

Output: RISC-V assembly.

Responsibilities:

1. Assign physical registers to virtual temporaries.
2. Spill excess values to the stack when necessary.
3. Emit function prologue and epilogue.
4. Print final assembly text.

Recommended allocation algorithm:

Linear scan is a good fit for a course project because it is significantly easier to implement than graph coloring and still produces acceptable results on small to medium test programs.

## 5. Frontend Design

### 5.1 AST Structure

The AST should remain syntax-oriented. Suggested node groups:

1. `CompUnit`, `FuncDef`, `Decl`, `Stmt`, `Expr`.
2. Expression nodes for literals, identifiers, unary operators, binary operators, calls, and indexing.
3. Statement nodes for block, expression statement, branch, loop, break, continue, and return.
4. Type syntax can be represented by one shared frontend `Type` node, while parser entry points still enforce the different grammar constraints for variable types and function return types.

The AST should store spans, but not backend information.

### 5.2 Symbol and Type System

A minimal symbol entry should include:

1. Name.
2. Kind: variable, constant, function, parameter.
3. Type.
4. Scope depth or owner.
5. Optional storage metadata used later in IR generation.

The type system can start with:

1. Scalar integer.
2. Boolean.
3. Void.
4. Array of element type and length.
5. Function signature.

## 6. Koopa IR Strategy

The compiler should treat Koopa IR as the canonical middle-end program form.

### 6.1 IR Generation Rules

Suggested lowering rules:

1. Each function becomes one Koopa IR function.
2. Each structured control-flow construct becomes explicit basic blocks.
3. Short-circuit logical operators should be lowered with branches rather than forced eager evaluation.
4. Variables with addressable storage use `alloc`, `load`, and `store` patterns.
5. Global constants and arrays should be emitted as Koopa global objects.

### 6.2 Optimization Organization

Optimization passes should be implemented as independent transformations over the Koopa IR program.

Recommended pass manager interface:

```rust
trait IrPass {
    fn name(&self) -> &'static str;
    fn run(&mut self, program: &mut Program) -> bool;
}
```

The boolean result indicates whether the pass changed the IR. This makes it easier to run simple fixed-point optimization loops if needed.

## 7. Backend Design for RISC-V

### 7.1 Target Assumptions

The backend targets RISC-V 32-bit integer code first.

This keeps the initial project scope manageable. If later extensions require wider integers or floating point, the backend can be extended after the core integer pipeline is stable.

### 7.2 Calling Convention

The backend should follow a consistent RISC-V calling convention for:

1. Argument passing.
2. Return values.
3. Caller-saved and callee-saved registers.
4. Stack growth and frame layout.

Even if the full ABI is not implemented in every edge case, the subset used by the compiler must be internally consistent and clearly documented.

### 7.3 Instruction Representation

Suggested backend layers:

1. Virtual register based machine instruction nodes.
2. Register allocation over that virtual form.
3. Final text emission after physical register assignment.

This is easier to maintain than emitting assembly directly during Koopa IR traversal.

## 8. Suggested Project Layout

```text
src/
├── main.rs
├── cli.rs
├── driver.rs
├── config.rs
├── frontend/
│   ├── token.rs
│   ├── lexer.rs
│   ├── ast.rs
│   ├── parser.rs
│   └── normalize.rs
├── sema/
│   ├── symbol.rs
│   ├── scope.rs
│   ├── types.rs
│   ├── resolve.rs
│   └── check.rs
├── ir/
│   ├── builder.rs
│   ├── koopa_gen.rs
│   └── dump.rs
├── opt/
│   ├── pass_manager.rs
│   ├── const_fold.rs
│   ├── const_prop.rs
│   ├── dce.rs
│   └── cfg_simplify.rs
├── backend/
│   └── riscv/
│       ├── inst.rs
│       ├── lower.rs
│       ├── frame.rs
│       ├── regalloc.rs
│       └── emit.rs
└── support/
    ├── span.rs
    ├── diag.rs
    ├── source.rs
    └── intern.rs
```

## 9. Diagnostics and Testing

### 9.1 Diagnostics

All stages should report structured diagnostics with:

1. Error kind.
2. Source span.
3. Human-readable message.
4. Optional note or hint.

### 9.2 Testing Plan

The project should include:

1. Unit tests for lexer, parser, semantic analysis, and small IR builders.
2. Integration tests from SysY source to Koopa IR.
3. Backend tests from Koopa IR to RISC-V assembly.
4. End-to-end tests that run compiled programs through the expected toolchain.
5. Regression tests for every optimization pass.

## 10. Milestone Plan

Recommended implementation order:

1. Frontend correctness: lexer, parser, AST, semantic analysis.
2. Koopa IR generation for the basic SysY subset.
3. RISC-V backend without optimization.
4. End-to-end testing.
5. Incremental optimization passes.
6. Language extensions if schedule permits.

## 11. Expected Outcome

At the end of the project, the compiler should:

1. Correctly compile the SysY core subset.
2. Produce valid Koopa IR for accepted programs.
3. Generate runnable RISC-V target code.
4. Demonstrate at least a small but measurable optimization effect.
5. Remain modular enough for later feature extension and classroom presentation.
