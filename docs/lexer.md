# Lexer Module Documentation

## 1. Purpose

The lexer converts source text into a stream of tokens for the parser.

Current implementation goals:

1. Recognize identifiers, keywords, integer literals, boolean literals, operators, and delimiters.
2. Skip whitespace and comments.
3. Record source positions for each token.
4. Report lexical errors as early as possible.

The lexer does **not** emit an EOF token. End of input is represented by the iterator returning `None`.

## 2. File Location

Lexer implementation:

`src/frontend/lexer.rs`

Related token definitions:

`src/frontend/token.rs`

Runnable token printing example:

`examples/lexer_tokens.rs`

## 3. Public Types

### `LexError`

Represents a lexical error.

Fields:

1. `kind: LexErrorKind` - the error category.
2. `span: Span` - the source range where the error happened.

Display behavior:

`LexError` prints as `message @ start..end`.

### `LexErrorKind`

Current error kinds:

1. `UnexpectedCharacter(char)`
2. `InvalidNumberLiteral`
3. `UnterminatedBlockComment`

Display behavior:

1. `UnexpectedCharacter('&')` prints as `unexpected character \`&\``
2. `InvalidNumberLiteral` prints as `invalid number literal`
3. `UnterminatedBlockComment` prints as `unterminated block comment`

### `Lexer<'src>`

The main lexer type. It owns no source text; it borrows the input string.

### `Token`

Represents one lexed token together with its source span.

Fields:

1. `kind: TokenKind` - the token category and payload.
2. `span: Span` - the covered source range.

Display behavior:

`Token` prints as `token-kind @ start..end`.

### `TokenKind`

Represents the token category.

Payload-bearing variants keep the original source text or value:

1. `Identifier(String)`
2. `IntLiteral(String)`
3. `BoolLiteral(bool)`

Keyword, operator, and delimiter variants are represented by dedicated enum cases.

### `TokenKind::lexeme`

```rust
let kind = TokenKind::Identifier("answer".into());
assert_eq!(kind.lexeme(), "answer");
```

Usage:

Return the source-text form of any token kind.

Examples:

1. `TokenKind::KwIf.lexeme()` returns `"if"`
2. `TokenKind::Plus.lexeme()` returns `"+"`
3. `TokenKind::IntLiteral("42".into()).lexeme()` returns `"42"`

Display behavior:

`TokenKind` prints as its lexeme.

## 4. Public API Usage

### `Lexer::new`

```rust
let lexer = Lexer::new("const int x = 1;");
```

Usage:

Create a lexer from a source string when you want to iterate token by token.

### `Lexer::tokenize`

```rust
let tokens = Lexer::tokenize("return 0;")?;
```

Usage:

Use this helper when you want to lex the whole input at once and collect all tokens into `Vec<Token>`.

Return type:

`Result<Vec<Token>, LexError>`

### `Iterator for Lexer`

`Lexer` implements:

```rust
Iterator<Item = Result<Token, LexError>>
```

Usage:

```rust
let lexer = Lexer::new("a + b");
for token in lexer {
    let token = token?;
    println!("{}", token.kind);
}
```

Behavior:

1. `Some(Ok(token))` means one token was successfully produced.
2. `Some(Err(error))` means lexing failed.
3. `None` means end of input.

## 5. Internal Function Usage

This section records the purpose of each function in `lexer.rs`.

### `next_token(&mut self) -> Result<Option<Token>, LexError>`

Usage:

This is the core token-producing function used by the iterator implementation.

Responsibilities:

1. Skip trivia first.
2. Detect end of input.
3. Dispatch to identifier lexing, number lexing, or punctuation/operator lexing.
4. Return one token at a time.

### `lex_identifier(&mut self, start_byte, start) -> Token`

Usage:

Called when the current character satisfies `is_identifier_start`.

Responsibilities:

1. Consume the whole identifier-like sequence.
2. Convert the final text into either a keyword, a boolean literal, or a normal identifier via `TokenKind::from_identifier`.

### `lex_number(&mut self, start_byte, start) -> Result<Token, LexError>`

Usage:

Called when the current character is an ASCII digit.

Responsibilities:

1. Consume the entire identifier-continue sequence.
2. Treat the consumed text as a candidate number literal.
3. Validate it with `is_valid_number_literal`.
4. Return `IntLiteral` if valid, otherwise report `InvalidNumberLiteral`.

This design intentionally matches the identifier strategy: consume first, validate after.
The lexer validates only the spelling of decimal, octal, and hexadecimal integer literals. It keeps the original literal text in `TokenKind::IntLiteral(String)`; numeric conversion and range checking happen later in semantic analysis.

### `skip_trivia(&mut self) -> Result<(), LexError>`

Usage:

Called before reading the next real token.

Responsibilities:

1. Skip whitespace.
2. Skip line comments beginning with `//`.
3. Skip block comments beginning with `/*` and ending with `*/`.
4. Report `UnterminatedBlockComment` if a block comment is not closed.

### `starts_with(&mut self, expected: &str) -> bool`

Usage:

Look ahead without consuming characters.

Responsibilities:

1. Check whether the remaining input starts with a specific string.
2. Support comment recognition such as `//`, `/*`, and `*/`.

### `consume_if(&mut self, expected: char) -> bool`

Usage:

Consume a character only if it matches the expected one.

Responsibilities:

1. Help build two-character operators such as `==`, `!=`, `<=`, `>=`, `&&`, and `||`.

### `peek(&mut self) -> Option<(usize, char)>`

Usage:

Inspect the current input character without consuming it.

Responsibilities:

1. Support lookahead in all lexing branches.

### `bump(&mut self) -> Option<(usize, char)>`

Usage:

Consume one character and advance lexer state.

Responsibilities:

1. Move the cursor forward.
2. Update byte offset.
3. Update line and column information.

## 6. Helper Functions

### `is_identifier_start(ch: char) -> bool`

Usage:

Check whether a character can start an identifier.

Rule:

`_` or ASCII alphabetic.

### `is_identifier_continue(ch: char) -> bool`

Usage:

Check whether a character can continue an identifier.

Rule:

`_` or ASCII alphanumeric.

### `is_valid_number_literal(literal: &str) -> bool`

Usage:

Validate a candidate integer literal after the lexer has already consumed it.

Currently supported forms:

1. Decimal, such as `123`
2. Octal, such as `077`
3. Hexadecimal, such as `0x2a` or `0X2A`

Rejected examples:

1. `09`
2. `123_abc`
3. `0x1g`

This helper does not check whether the literal fits in any target integer type. A very large but well-formed literal is accepted lexically and rejected by semantic analysis if it cannot be represented as `i64`.

## 7. Position Tracking

Each token stores a `Span`, and each `Span` contains:

1. `start: SourcePos`
2. `end: SourcePos`

Each `SourcePos` contains:

1. `byte`
2. `line`
3. `column`

This information is intended for diagnostics in later compiler stages.

## 8. Example

For input:

```text
const bool flag = true && false;
```

The lexer produces tokens whose `TokenKind` values are equivalent to:

```text
KwConst
KwBool
Identifier("flag")
Assign
BoolLiteral(true)
AndAnd
BoolLiteral(false)
Semicolon
```

If printed through `Display`, the same tokens look like:

```text
const @ 1:1..1:6
bool @ 1:7..1:11
flag @ 1:12..1:16
= @ 1:17..1:18
true @ 1:19..1:23
&& @ 1:24..1:26
false @ 1:27..1:32
; @ 1:32..1:33
```

To run a complete demo:

```bash
cargo run --example lexer_tokens
```

## 9. Current Notes

1. The lexer only supports integer literals for now.
2. The lexer currently uses ASCII-oriented rules for identifiers and digits.
3. End of input is handled by iterator termination, not by a dedicated EOF token.
4. This module is ready to be used as the token source for the parser.
