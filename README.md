# SysY Compiler

This repository contains a SysY compiler project for the Compiler course of Peking University, Spring 2026.

The compiler is written in Rust. It accepts SysY source code, performs frontend analysis, semantic checking, IR generation, several optimization passes, and finally emits RISC-V assembly. The full course report is available in [`report.pdf`](report.pdf).

## Features

- Lexer and parser for SysY source programs
- Syntax AST and semantic AST construction
- Symbol-table construction, type checking, and control-flow validation
- Repository-owned intermediate representation
- Optimization passes including CFG cleanup, constant propagation, mem2reg, algebraic simplification, common-subexpression elimination, loop-invariant code motion, induction-variable strength reduction, and dead-code elimination
- RISC-V backend with register allocation, stack-frame layout, assembly emission, and small peephole cleanup

## SysY Extensions

Besides the normal SysY language, this compiler supports several small extensions:

- Boolean type and boolean literals
- Pointer types, pointer dereference, and address-of expressions
- Function declarations before definitions or without definitions
- More complete C-style declarators, including pointer and array combinations
- Extended expressions such as assignment expressions, comma expressions, pointer operations, and richer unary/binary operators

## Project Layout

```text
src/
  frontend/   Lexing, parsing, and syntax AST
  sema/       Semantic analysis, symbol tables, and type checking
  ir/         IR data structures, generation, formatting, and dataflow helpers
  opt/        Optimization passes and optimization pipeline
  backend/    Register allocation and RISC-V assembly generation
  main.rs     Command-line compiler entry point

docs/         Design notes for each compiler stage
examples/     Small examples for lexer, parser, IR, and code generation
report.pdf    Course project report
```

## Build

```bash
cargo build
```

The compiler binary is named `compiler`.

## Usage

```bash
cargo run --bin compiler -- -riscv input.sy -o output.s
cargo run --bin compiler -- -ir input.sy -o output.ir
```

Available output modes:

- `-riscv`: emit RISC-V assembly
- `-perf`: emit RISC-V assembly using the same current backend path
- `-ir`: emit the optimized textual IR

If `-o` is omitted, the output is printed to stdout.

## Testing

```bash
cargo test
```

The test suite covers the frontend, semantic analysis, IR generation, optimization passes, and backend behavior.

## Documentation

More details are available in:

- [`docs/technical_design.md`](docs/technical_design.md)
- [`docs/frontend.md`](docs/frontend.md)
- [`docs/sema.md`](docs/sema.md)
- [`docs/ir.md`](docs/ir.md)
- [`docs/opt.md`](docs/opt.md)
- [`docs/backend.md`](docs/backend.md)
