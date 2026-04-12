# Parser Module Documentation

## 1. Purpose

The parser consumes a token iterator and produces AST nodes.

Current implementation goals:

1. Parse expressions into `Expr` values from `src/frontend/ast.rs`.
2. Keep each parser as a distinct concrete type.
3. Expose all parsers through one uniform interface: `parser.parse(&mut state)`.
4. Allow parsers to be combined sequentially without type erasure.
5. Respect unary, binary, call, and index precedence.
6. Preserve source spans on every constructed expression.
7. Report structured parse errors with the failing span.

The current parser only handles expressions. It does not yet parse declarations, statements, or full translation units.

## 2. File Location

Parser implementation:

`src/frontend/parser.rs`

Related AST definitions:

`src/frontend/ast.rs`

Related token definitions:

`src/frontend/token.rs`

## 3. Public Types

### `ParseError`

Represents a parse failure.

Fields:

1. `kind: ParseErrorKind` - the specific parser error.
2. `span: Span` - the source range associated with the failure.

Display behavior:

`ParseError` prints as `message @ start..end`.

### `ParseErrorKind`

Current error kinds:

1. `UnexpectedToken { expected, found }`
2. `UnexpectedEnd { expected }`

### `Parser`

Represents a parser with an associated output type.

Key properties:

1. Every concrete parser type implements the same `Parser` trait.
2. Parsing always goes through `parser.parse(&mut state)`.
3. Parsers are consumed by value through `self`, so parser values are expected to be cheap to copy or move.
4. No parser is stored behind trait objects in the public design.

### `ExpressionParser`

The public entry parser for expressions.

Usage:

Construct the zero-sized parser value directly as `ExpressionParser` and call `.parse(&mut state)`.

### `sequencial_parser!`

Builds a parser that runs several concrete parsers left to right on the same `ParserState`.

Expansion model:

1. One parser expands to that parser directly.
2. Multiple parsers expand into nested `ThenParser` values.
3. The output type is right-nested tuples.

Example output shape:

`sequencial_parser!(p1, p2, p3)` returns `(O1, (O2, O3))`.

### `ParserState<I>`

Owns the shared token stream and parser-local state.

Fields managed internally:

1. A `Peekable<I>` token iterator.
2. The span of the last consumed token.
3. A stop-condition predicate over `TokenKind`.

Usage:

Use `ParserState` when you want to parse one grammar fragment from a token stream while keeping the remaining tokens available for later parsing.

## 4. Public API Usage

### `ParserState::new`

```rust
use lab::frontend::lexer::Lexer;
use lab::frontend::parser::{ExpressionParser, Parser, ParserState};

let tokens = Lexer::tokenize("foo(1) + bar")?;
let mut state = ParserState::new(tokens.into_iter());
let expr = ExpressionParser.parse(&mut state)?;
```

Usage:

Construct shared parser state over an existing token iterator.

### `ExpressionParser`

Usage:

Parse the next expression without requiring the iterator to be exhausted.

This is intended for larger parsers that will later consume additional grammar after an expression.

### `sequencial_parser!`

Usage:

Combine several concrete parsers into one parser that runs them left-to-right on the same `ParserState`.

Example:

```rust
use lab::frontend::parser::{ExpressionParser, Parser, ParserState, sequencial_parser};

let parser = sequencial_parser!(ExpressionParser, ExpressionParser);
let mut state = ParserState::new(tokens.into_iter());
let (lhs, rhs) = parser.parse(&mut state)?;
```

For three or more parsers, the result is right-associated:

```rust
let parser = sequencial_parser!(p1, p2, p3);
let value = parser.parse(&mut state)?;
// value: (o1, (o2, o3))
```

## 5. Supported Expression Forms

The current expression parser supports:

1. Identifiers
2. Integer literals
3. Boolean literals
4. Parenthesized expressions
5. Unary `+`, `-`, and `!`
6. Binary `,`, `=`, `*`, `/`, `%`, `+`, `-`, `<`, `<=`, `>`, `>=`, `==`, `!=`, `&&`, and `||`
7. Function calls such as `foo(1, x)`
8. Index expressions such as `arr[i + 1]`

Call arguments are parsed by repeatedly parsing one expression under a temporary stop condition that hides `,` from the inner expression parser. The call parser then consumes either `,` or the closing `)` itself.

Associativity rules:

1. Unary operators bind tighter than binary operators.
2. Calls and indexing bind tighter than unary operators.
3. `=` is right-associative.
4. All other current binary operators are left-associative.

Precedence overview, from lowest to highest:

1. `,`
2. `=`
3. `||`
4. `&&`
5. `==`, `!=`
6. `<`, `<=`, `>`, `>=`
7. `+`, `-`
8. `*`, `/`, `%`

## 6. Stop Conditions

`ParserState` owns a `stop_condition: fn(&TokenKind) -> bool`.

Behavior:

1. `peek_token` returns `None` when the next token satisfies the current stop condition.
2. `with_stop_condition` temporarily installs a different stop predicate while a nested parse runs.
3. Nested parsers use this to keep delimiter handling local to the construct that owns the delimiter.

Current uses:

1. Call argument parsing stops expression parsing at `,`, then the call parser consumes either `,` or `)`.
2. Index expressions and parenthesized expressions temporarily disable stop filtering with `never_stop`.

## 7. Span Behavior

Every constructed `Expr` includes a `span`.

Rules:

1. Literals and identifiers use the token span directly.
2. Unary expressions span from the operator to the end of the operand.
3. Binary expressions span from the start of the left operand to the end of the right operand.
4. Call expressions span from the start of the callee to the closing `)`.
5. Index expressions span from the start of the base expression to the closing `]`.
6. Parenthesized expressions reuse the inner node kind and widen its span to include the surrounding parentheses.

## 8. Testing Coverage

Current parser tests cover:

1. Uniform parser usage through `parser.parse(&mut state)`.
2. Sequential composition through `sequencial_parser!`.
3. Binary precedence.
4. Unary plus postfix chaining.
5. Grouped-expression span preservation.
6. Trailing-token rejection for complete parses.
7. Missing closing delimiter reporting.
8. Incremental parsing through `ExpressionParser`.
9. Right-associative assignment parsing.
10. Comma-expression parsing.
11. Keeping call-argument separators outside nested argument expressions.
12. Parsing assignment statements as expression statements rather than a dedicated assignment-statement AST node.
