# Parser Module Documentation

## 1. Purpose

The parser consumes a token iterator and produces expression AST nodes.

Current implementation goals:

1. Parse expressions into `Expr` values from `src/frontend/ast.rs`.
2. Respect unary, binary, call, and index precedence.
3. Respect binary operator associativity, including right-associative assignment.
4. Preserve source spans on every constructed expression.
5. Report structured parse errors with the failing span.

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

### `ParserState<I>`

Owns the shared token stream and parser-local state.

Fields managed internally:

1. A `Peekable<I>` token iterator.
2. The span of the last consumed token.
3. A stop-condition predicate over `TokenKind`.

Usage:

Use `ParserState` when you want to parse one expression from a token stream while keeping the remaining tokens available for later parsing.

### Parser structs

The expression parser is split into specialized parser structs that cooperate through shared `ParserState`.

Current parser structs:

1. `ExpressionParser`
2. `BinaryExpressionParser`
3. `UnaryExpressionParser`
4. `PostfixExpressionParser`
5. `CallExpressionParser`
6. `IndexExpressionParser`
7. `PrimaryExpressionParser`

Only `ExpressionParser` is part of the external parsing entry surface. The others are internal implementation details.

## 4. Public API Usage

### `ParserState::new`

```rust
use lab::frontend::lexer::Lexer;
use lab::frontend::parser::{ExpressionParser, ParserState};

let tokens = Lexer::tokenize("foo(1) + bar")?;
let mut state = ParserState::new(tokens.into_iter());
let expr = ExpressionParser::parse(&mut state)?;
```

Usage:

Construct shared parser state over an existing token iterator.

### `ExpressionParser::parse`

Usage:

Parse the next expression from the iterator without requiring the iterator to be exhausted.

This is intended for larger parsers that will later consume additional grammar after an expression.

Return type:

`Result<Expr, ParseError>`

### `ParserState::peek_token`

Usage:

Inspect the next visible token. If the current stop condition matches the next token kind, `peek_token` behaves as though the stream has ended for the current parser layer.

This is how call-argument parsing can stop at `,` without treating the separator as part of the current argument expression.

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

Call arguments are parsed by repeatedly parsing a single expression under a temporary stop condition that hides `,` from the inner expression parser. The call parser then consumes either `,` or the closing `)` itself.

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

1. Binary precedence
2. Unary plus postfix chaining
3. Grouped-expression span preservation
4. Trailing-token rejection for complete parses
5. Missing closing delimiter reporting
6. Incremental parsing through `ExpressionParser::parse`
7. Right-associative assignment parsing
8. Comma-expression parsing
9. Keeping call-argument separators outside nested argument expressions
