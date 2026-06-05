# Parser Module Documentation

## 1. Purpose

The parser consumes a token sequence and produces a full frontend AST.

Current implementation goals:

1. Parse a complete translation unit into `CompUnit`.
2. Support declarations, function definitions, blocks, statements, and expressions.
3. Preserve source spans on all AST nodes.
4. Report structured parse errors with precise spans.
5. Keep the public API narrow and expose only one parser entry point.

## 2. File Location

Parser implementation:

`src/frontend/parser.rs`

Related AST definitions:

`src/frontend/ast.rs`

Current syntax type nodes:

`BType` and `BTypeKind`

Runnable parsing example:

`examples/parse_ast.rs`

## 3. Public API

### `parse_comp_unit(tokens: Vec<Token>) -> Result<CompUnit, ParseError>`

This is the only public parser entry point.

Usage:

1. Tokenize the source with `Lexer::tokenize`.
2. Pass the resulting `Vec<Token>` into `parse_comp_unit`.
3. Receive either a complete `CompUnit` or a `ParseError`.

Example:

```rust
use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;

let tokens = Lexer::tokenize("int main() { return 0; }")?;
let unit = parse_comp_unit(tokens)?;
println!("{unit}");
```

Behavior:

1. Parsing starts at the translation-unit level.
2. The parser requires the full token stream to be consumed.
3. Extra trailing tokens are reported as `UnexpectedToken { expected: "end of input", .. }`.

### `ParseError`

Represents a parse failure.

Fields:

1. `kind: ParseErrorKind`
2. `span: Span`

Display behavior:

`ParseError` prints as `message @ start..end`.

### `ParseErrorKind`

Current error kinds:

1. `UnexpectedToken { expected, found }`
2. `UnexpectedEnd { expected }`

The `expected` message uses the parser's diagnostic wording, for example `` `)` `` or `declaration or function`.

When a parser branch probes multiple alternatives and all alternatives fail, the parser reports the most specific candidate error that progressed farthest through the token stream. Token errors are ranked by the unexpected token's start byte, and end-of-input errors are ranked by the last token's end byte. If candidate errors have the same rank, the later alternative wins.

## 4. Supported Grammar Surface

The parser currently handles:

1. Translation units made of top-level declarations, function declarations, and function definitions.
2. `const` declarations.
3. Variable declarations with optional expression or braced-list initializers.
4. Declarators built from identifiers, pointer prefixes, grouping parentheses, and array suffixes.
5. Function declarations ending in `;`, and function definitions with parameter lists and block bodies.
6. Block statements.
7. `if` / `else`.
8. `while`.
9. `break`, `continue`, and `return`.
10. Expression statements, including empty `;`.
11. Expressions with identifiers, integer literals, boolean literals, grouping, unary operators, binary operators, function calls, indexing, pointer dereference, and address-of.

Declarator behavior:

1. `ConstDef` and `VarDef` store a `frontend::ast::Declarator`.
2. `Declarator` stores the parsed identifier plus a flat `ops: Vec<DeclaratorOp>` sequence.
3. `DeclaratorOp::Pointer` records prefix `*` operators and `DeclaratorOp::Array` records suffix `[]`.
4. Array dimensions stay syntax-level expressions in the frontend AST, and `[]` is represented as `length: None`.
5. Multi-dimensional arrays are parsed outermost-first, so `matrix[a][b]` stores `a` before `b` in `ops`.
6. The parser accepts omitted array lengths uniformly; later semantic checking decides whether a given `[]` is valid in context.
7. `ConstDef` and `VarDef` initializers use `InitVal`, which stores either an expression or a nested braced initializer list.

## 5. Expression Parsing

Expressions are parsed internally with precedence climbing.

Associativity rules:

1. Calls and indexing bind tighter than unary operators.
2. Unary operators bind tighter than binary operators.
3. `=` is right-associative.
4. Other current binary operators are left-associative.

Current unary operators:

1. `+`
2. `-`
3. `!`
4. `&` for address-of
5. `*` for pointer dereference

Precedence overview, from lowest to highest:

1. `,`
2. `=`
3. `||`
4. `&&`
5. `==`, `!=`
6. `<`, `<=`, `>`, `>=`
7. `+`, `-`
8. `*`, `/`, `%`

Special handling for comma-delimited subexpressions:

1. Expression declaration initializers and call arguments parse with minimum precedence equal to `=` precedence.
2. This keeps assignment expressions inside the subexpression.
3. This leaves outer delimiter commas to the owning parser.

## 6. AST Output

The AST is printed through `Display` on `CompUnit`.

Output style:

1. Recursive tree printing.
2. Two-space indentation per nesting level.
3. One line per node.
4. Parent nodes print before their children.

Example:

```text
CompUnit
  FuncDef name=main return=int
    Params
    Body
      Block
        Return
          IntLiteral value=0
```

To run the end-to-end demo:

```bash
cargo run --example parse_ast
```

## 7. Internal Structure

The parser keeps several small concrete parser types internally, such as:

1. `CompUnitParser`
2. `StmtParser`
3. `ExpressionParser`
4. `BinaryExpressionParser`

These are implementation details and are intentionally not public.

The public surface is limited to:

1. `parse_comp_unit`
2. `ParseError`
3. `ParseErrorKind`

Backtracking probes use internal helpers. Plain `try_parse` rewinds and drops errors for optional syntax checks, while branch-selection parsers such as `CompUnitParser` and `BlockItemParser` keep the best candidate error so failed top-level items and failed block items report the deepest concrete syntax problem instead of only a broad category.

## 8. Span Behavior

All AST nodes store spans.

Representative rules:

1. Leaf nodes use token spans directly.
2. Unary expressions span from operator to operand end.
3. Binary expressions span from left operand start to right operand end.
4. Call expressions span from callee start to closing `)`.
5. Index expressions span from base start to closing `]`.
6. Parenthesized expressions widen the inner span to include the parentheses.
7. Statements and declarations extend to their owning delimiter, typically `;` or `}`.

## 9. Testing Coverage

Current parser tests cover:

1. Operator precedence.
2. Unary, call, index, and pointer-dereference chaining.
3. Grouped-expression span preservation.
4. Trailing-token rejection for complete expression parses in internal tests.
5. Missing closing delimiter reporting.
6. Right-associative assignment parsing.
7. Comma-expression parsing.
8. Keeping commas outside declaration initializers and call arguments.
9. Translation-unit parsing.
10. `if` / `else`, `while`, and expression statements.
11. Mixed declarations and statements inside blocks.
12. Farthest-error reporting for failed top-level and block-item alternatives.
