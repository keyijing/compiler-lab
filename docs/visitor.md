# Semantic Visitor Documentation

## 1. Purpose

`src/sema/visitor.rs` provides a minimal reusable visitor for the normalized semantic tree in `src/sema/ast.rs`.

It exists to support passes that need:

1. explicit traversal order
2. local pass state such as scope depth or loop depth
3. synthesized results for expression nodes

There is no frontend visitor anymore. The visitor layer is semantic-only.

## 2. Related Files

1. `src/sema/ast.rs`
2. `src/sema/visitor.rs`
3. `src/sema/analyze.rs`

## 3. Core API

### `AstVisitor`

```rust
pub trait AstVisitor {
    type Error;
    type Output: Default;

    fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
        default_visit(self, node)
    }
}
```

Key properties:

1. there is only one entry point: `visit`
2. each pass picks its own error type
3. each pass picks its own synthesized output type
4. `default_visit` performs the standard recursive walk

### `default_visit`

`default_visit` walks child nodes according to `NodeKind` and returns `V::Output::default()` for nodes that do not synthesize a special value.

This keeps simple visitors small:

1. override only the nodes you care about
2. delegate everything else to `default_visit`

## 4. Tree Being Visited

The visitor runs on the semantic tree produced by:

```rust
let root = normalize_comp_unit(&unit);
```

Important semantic node kinds:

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

`Node::iter()` and `seq_iter(...)` are convenience helpers for flattening `Seq` chains when iteration is easier than a visitor.

## 5. Current Main User

The main visitor-based pass is `Analyzer` in `src/sema/analyze.rs`.

The IR-generation pass under `src/ir/gen.rs` is intentionally not visitor-based right now. It needs explicit control over current basic block, terminators, and short-circuit lowering, so hand-written recursive lowering is clearer than trying to fit everything into `default_visit(...)`.

`Analyzer` uses:

1. `type Output = Option<NodeValue>`
2. `None` for non-expression nodes
3. `Some(NodeValue)` for expression nodes

This matches the current semantic model: only expressions synthesize a value category, type, and optional folded constant value.

`NodeValue` currently contains:

```rust
NodeValue {
    ty: Type,
    is_lvalue: bool,
    value: Option<i64>,
}
```

## 6. When To Override `visit`

Override `visit` when:

1. entering or leaving a node changes pass state
2. traversal order matters
3. the node synthesizes a result

Representative `Analyzer` cases:

1. `FuncDef`: enter function scope, visit body, leave function scope
2. `Block`: enter block scope, visit children, leave block scope
3. `While`: adjust loop depth only around the body
4. expression nodes: compute `NodeValue`

## 7. Example

This visitor counts identifier nodes in the normalized semantic tree:

```rust
use lab::sema::ast::{normalize_comp_unit, Node, NodeKind};
use lab::sema::visitor::{default_visit, AstVisitor};

#[derive(Default)]
struct CountVisitor;

impl AstVisitor for CountVisitor {
    type Error = ();
    type Output = usize;

    fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
        match &node.kind {
            NodeKind::Identifier(_) => Ok(1),
            NodeKind::Seq { item, next } => Ok(self.visit(item)? + self.visit(next)?),
            NodeKind::Unary { operand, .. } => self.visit(operand),
            NodeKind::Binary { lhs, rhs, .. } => Ok(self.visit(lhs)? + self.visit(rhs)?),
            NodeKind::Call { args, .. } => args
                .iter()
                .map(|arg| self.visit(arg))
                .collect::<Result<Vec<_>, _>>()
                .map(|counts| counts.into_iter().sum()),
            _ => default_visit(self, node),
        }
    }
}
```

## 8. Practical Rules

When adding a visitor-based pass:

1. start from `normalize_comp_unit(...)`
2. keep traversal state in the visitor struct
3. use `default_visit` only when its traversal order already matches the pass
4. do not manually recurse and then call `default_visit` on the same node
5. prefer `Option<...>` output when only some node classes synthesize values

## 9. Non-Goals

This visitor intentionally does not provide:

1. enter/leave callbacks
2. mutation helpers
3. separate frontend-AST traversal support
4. multi-method dispatch like `visit_stmt` / `visit_expr`

If those become necessary, they should be introduced only after a concrete pass needs them.
