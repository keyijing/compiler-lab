# Frontend Design

## 1. Scope

The frontend converts source text into the syntax tree consumed by semantic analysis.

Current flow:

```text
source text
-> frontend::lexer::Lexer
-> Vec<frontend::token::Token>
-> frontend::parser::parse_comp_unit
-> frontend::ast::CompUnit
```

The frontend is intentionally syntax-oriented. It preserves source spelling and spans, but semantic questions such as integer range checks, array-length validation, and type conversions are handled later in `src/sema`.

## 2. Source Layout

```text
src/frontend/
├── ast.rs
├── lexer.rs
├── mod.rs
├── parser.rs
└── token.rs
```

Responsibilities:

1. `token.rs`: token kinds plus source-position and span types
2. `lexer.rs`: source text to tokens
3. `ast.rs`: frontend syntax tree and AST display printer
4. `parser.rs`: token stream to `CompUnit`

Useful examples:

1. `examples/lexer_tokens.rs` prints the token stream for sample source.
2. `examples/parse_ast.rs` prints the frontend AST.

## 3. Tokens And Spans

`Token` pairs a `TokenKind` with a `Span`.

`TokenKind` covers:

1. identifiers, integer literals, and boolean literals
2. keywords such as `const`, `int`, `bool`, `void`, `if`, `while`, and `return`
3. arithmetic, comparison, logical, assignment, and delimiter tokens

Payload-bearing tokens keep their source spelling where it matters:

1. `Identifier(String)` stores the identifier text.
2. `IntLiteral(String)` stores the original literal text.
3. `BoolLiteral(bool)` stores the normalized boolean value.

Each `Span` has a `start` and `end` `SourcePos`. A source position records byte offset, line, and column, which lets later diagnostics report precise source ranges without re-scanning the input.

## 4. Lexing

Public lexer entries:

```rust
let lexer = Lexer::new(source);
let tokens = Lexer::tokenize(source)?;
```

`Lexer` also implements:

```rust
Iterator<Item = Result<Token, LexError>>
```

Lexing behavior:

1. whitespace and `//` or `/* ... */` comments are skipped
2. identifiers use ASCII-oriented rules: `_` or ASCII alphabetic to start, then `_` or ASCII alphanumeric to continue
3. identifier-like text is mapped to keywords and boolean literals through `TokenKind::from_identifier`
4. integer literals support decimal, octal, and hexadecimal spelling
5. the lexer validates only literal spelling and leaves numeric conversion to semantic analysis
6. end of input is represented by iterator termination, not by an EOF token

`next_token` is the internal dispatcher: it skips trivia, checks for end of input, then routes to identifier, number, or punctuation/operator handling. Two-character operators such as `==`, `!=`, `<=`, `>=`, `&&`, and `||` are recognized with one-character lookahead; single `&` is a unary address-of token, while lone `|` remains invalid.

Current lexical errors:

1. `UnexpectedCharacter(char)`
2. `InvalidNumberLiteral`
3. `UnterminatedBlockComment`

`LexError` stores both the error kind and the span where the problem was found.

## 5. Parsing

The public parser surface is deliberately small:

```rust
let unit = parse_comp_unit(tokens)?;
```

The parser consumes the full token stream and returns either a `CompUnit` or a `ParseError`. Extra trailing tokens are rejected as an unexpected token where the parser expected end of input. For ambiguous top-level or block-item alternatives, parse errors prefer the candidate that advanced farthest before failing.

The supported syntax surface includes:

1. top-level declarations, function declarations, and function definitions
2. `const` and variable declarations
3. pointer and array declarators
4. function parameters and block bodies
5. `if` / `else`, `while`, `break`, `continue`, and `return`
6. expression statements, including empty statements
7. unary, binary, call, index, assignment, and comma expressions, including pointer dereference and address-of

Expression parsing uses precedence climbing. Assignment is right-associative; the other current binary operators are left-associative. Calls and indexing bind tighter than unary operators, and unary operators bind tighter than binary operators.

Function declarations use the same function-header shape as function definitions, but end in `;`. `FuncDef` stores that shared header as `decl: FuncDecl` plus the definition body, so later phases can work with one signature representation for both declared-only and defined functions.

## 6. Frontend AST

The frontend AST mirrors parsed syntax rather than semantic meaning.

Important nodes:

1. `CompUnit` and `CompUnitItem`
2. `Decl`, `ConstDecl`, `VarDecl`, `ConstDef`, and `VarDef`
3. `Declarator` and `DeclaratorOp`
4. `InitVal`
5. `FuncDef` and `FuncParam`
6. `Block`, `BlockItem`, and `Stmt`
7. `Expr`, `UnaryOp`, and `BinaryOp`

Declarators keep pointer prefixes and array suffixes in a flat `Vec<DeclaratorOp>`. Array lengths remain syntax expressions, and an omitted length is represented as `None`; semantic analysis later decides which omitted lengths are valid and which array lengths are constant.

Declaration initializers are represented as `InitVal`, either a single expression or a braced initializer list. The frontend accepts the syntactic shape uniformly; semantic analysis decides which target types may use braced lists.

The AST implements `Display` as a simple tree printer with two-space indentation. This is mainly for tests and examples, not for source round-tripping.

## 7. Stage Boundaries

The frontend does:

1. validate token spelling
2. build syntax structure
3. preserve spans for diagnostics
4. keep literal and identifier spelling available to later stages

The frontend does not:

1. emit an EOF token
2. resolve names
3. check types or assignment legality
4. evaluate constant expressions
5. decide whether integer literals fit into `i64`
6. lower arrays, pointers, or short-circuit expressions

Those responsibilities belong to semantic analysis and IR generation.
