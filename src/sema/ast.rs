use crate::frontend::ast as syntax;
use crate::frontend::ast::{BType, BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::types::{ArrayLength, Type};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}

impl Node {
    pub fn nop(span: Span) -> Self {
        Self {
            kind: NodeKind::Nop,
            span,
        }
    }

    pub fn iter(&self) -> SeqIter<'_> {
        seq_iter(self)
    }

    fn seq(item: Node, next: Node) -> Self {
        let span = if matches!(next.kind, NodeKind::Nop) {
            item.span
        } else {
            Span {
                start: item.span.start,
                end: next.span.end,
            }
        };
        Self {
            kind: NodeKind::Seq {
                item: Box::new(item),
                next: Box::new(next),
            },
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Nop,
    Seq {
        item: Box<Node>,
        next: Box<Node>,
    },
    FuncDef(FuncDef),
    Decl(Decl),
    Block {
        item: Box<Node>,
    },
    If {
        condition: Box<Node>,
        then_branch: Box<Node>,
        else_branch: Box<Node>,
    },
    While {
        condition: Box<Node>,
        body: Box<Node>,
    },
    Break,
    Continue,
    Return(Box<Node>),
    Identifier(String),
    IntLiteral(String),
    BoolLiteral(bool),
    Unary {
        op: UnaryOp,
        operand: Box<Node>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    Call {
        callee: Box<Node>,
        args: Vec<Node>,
    },
    Index {
        base: Box<Node>,
        index: Box<Node>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDef {
    pub return_type: BType,
    pub name: String,
    pub params: Vec<Var>,
    pub body: Box<Node>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decl {
    pub var: Var,
    pub init: Box<Node>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Var {
    pub ty: Type,
    pub name: String,
    pub span: Span,
}

pub fn normalize_comp_unit(unit: &syntax::CompUnit) -> Node {
    *normalize_comp_unit_items(&unit.items, unit.span)
}

pub fn seq_iter(root: &Node) -> SeqIter<'_> {
    SeqIter {
        current: Some(root),
    }
}

pub struct SeqIter<'a> {
    current: Option<&'a Node>,
}

impl<'a> Iterator for SeqIter<'a> {
    type Item = &'a Node;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.current?;
        match &node.kind {
            NodeKind::Nop => {
                self.current = None;
                None
            }
            NodeKind::Seq { item, next } => {
                self.current = Some(next.as_ref());
                Some(item.as_ref())
            }
            _ => {
                self.current = None;
                Some(node)
            }
        }
    }
}

fn normalize_comp_unit_items(items: &[syntax::CompUnitItem], empty_span: Span) -> Box<Node> {
    chain_nodes(
        items
            .iter()
            .flat_map(normalize_comp_unit_item)
            .collect::<Vec<_>>(),
        empty_span,
    )
}

fn normalize_comp_unit_item(item: &syntax::CompUnitItem) -> Vec<Node> {
    match item {
        syntax::CompUnitItem::Decl(decl) => normalize_decl(decl),
        syntax::CompUnitItem::FuncDef(func) => vec![normalize_func_def(func)],
    }
}

fn normalize_decl(decl: &syntax::Decl) -> Vec<Node> {
    match decl {
        syntax::Decl::Const(decl) => decl
            .defs
            .iter()
            .map(|def| Node {
                kind: NodeKind::Decl(Decl {
                    var: normalize_var(decl.btype, &def.declarator, true),
                    init: Box::new(normalize_expr(&def.init)),
                }),
                span: def.span,
            })
            .collect(),
        syntax::Decl::Var(decl) => decl
            .defs
            .iter()
            .map(|def| Node {
                kind: NodeKind::Decl(Decl {
                    var: normalize_var(decl.btype, &def.declarator, false),
                    init: Box::new(
                        def.init
                            .as_ref()
                            .map(normalize_expr)
                            .unwrap_or_else(|| Node::nop(def.span)),
                    ),
                }),
                span: def.span,
            })
            .collect(),
    }
}

fn normalize_func_def(func: &syntax::FuncDef) -> Node {
    Node {
        kind: NodeKind::FuncDef(FuncDef {
            return_type: func.return_type,
            name: func.name.clone(),
            params: func.params.iter().map(normalize_param).collect(),
            body: Box::new(normalize_block(&func.body)),
            span: func.span,
        }),
        span: func.span,
    }
}

fn normalize_param(param: &syntax::FuncParam) -> Var {
    Var {
        ty: normalize_type(param.btype, &param.declarator, false),
        name: param.declarator.ident.name.clone(),
        span: param.span,
    }
}

fn normalize_var(btype: BType, declarator: &syntax::Declarator, is_const: bool) -> Var {
    Var {
        ty: normalize_type(btype, declarator, is_const),
        name: declarator.ident.name.clone(),
        span: declarator.span(),
    }
}

fn normalize_type(btype: BType, declarator: &syntax::Declarator, is_const: bool) -> Type {
    declarator.ops.iter().rev().fold(
        Type::from_btype(btype).with_const(is_const),
        |ty, op| match op {
            syntax::DeclaratorOp::Pointer { .. } => Type::Pointer(Box::new(ty)),
            syntax::DeclaratorOp::Array {
                length: Some(length),
                ..
            } => Type::Array {
                element: Box::new(ty),
                length: ArrayLength::Expr(Box::new(normalize_expr(length))),
            },
            syntax::DeclaratorOp::Array { length: None, .. } => Type::Array {
                element: Box::new(ty),
                length: ArrayLength::Omitted,
            },
        },
    )
}

fn normalize_block(block: &syntax::Block) -> Node {
    Node {
        kind: NodeKind::Block {
            item: chain_nodes(
                block
                    .items
                    .iter()
                    .flat_map(normalize_block_item)
                    .collect::<Vec<_>>(),
                block.span,
            ),
        },
        span: block.span,
    }
}

fn normalize_block_item(item: &syntax::BlockItem) -> Vec<Node> {
    match item {
        syntax::BlockItem::Decl(decl) => normalize_decl(decl),
        syntax::BlockItem::Stmt(stmt) => vec![normalize_stmt(stmt)],
    }
}

fn normalize_stmt(stmt: &syntax::Stmt) -> Node {
    match &stmt.kind {
        syntax::StmtKind::Expr(expr) => expr
            .as_ref()
            .map(normalize_expr)
            .unwrap_or_else(|| Node::nop(stmt.span)),
        syntax::StmtKind::Block(block) => normalize_block(block),
        syntax::StmtKind::If {
            condition,
            then_branch,
            else_branch,
        } => Node {
            kind: NodeKind::If {
                condition: Box::new(normalize_expr(condition)),
                then_branch: Box::new(normalize_stmt(then_branch)),
                else_branch: Box::new(
                    else_branch
                        .as_deref()
                        .map(normalize_stmt)
                        .unwrap_or_else(|| Node::nop(stmt.span)),
                ),
            },
            span: stmt.span,
        },
        syntax::StmtKind::While { condition, body } => Node {
            kind: NodeKind::While {
                condition: Box::new(normalize_expr(condition)),
                body: Box::new(normalize_stmt(body)),
            },
            span: stmt.span,
        },
        syntax::StmtKind::Break => Node {
            kind: NodeKind::Break,
            span: stmt.span,
        },
        syntax::StmtKind::Continue => Node {
            kind: NodeKind::Continue,
            span: stmt.span,
        },
        syntax::StmtKind::Return(expr) => Node {
            kind: NodeKind::Return(Box::new(
                expr.as_ref()
                    .map(normalize_expr)
                    .unwrap_or_else(|| Node::nop(stmt.span)),
            )),
            span: stmt.span,
        },
    }
}

fn normalize_expr(expr: &syntax::Expr) -> Node {
    let kind = match &expr.kind {
        syntax::ExprKind::Identifier(name) => NodeKind::Identifier(name.clone()),
        syntax::ExprKind::IntLiteral(value) => NodeKind::IntLiteral(value.clone()),
        syntax::ExprKind::BoolLiteral(value) => NodeKind::BoolLiteral(*value),
        syntax::ExprKind::Unary { op, operand } => NodeKind::Unary {
            op: *op,
            operand: Box::new(normalize_expr(operand)),
        },
        syntax::ExprKind::Binary { op, lhs, rhs } => NodeKind::Binary {
            op: *op,
            lhs: Box::new(normalize_expr(lhs)),
            rhs: Box::new(normalize_expr(rhs)),
        },
        syntax::ExprKind::Call { callee, args } => NodeKind::Call {
            callee: Box::new(normalize_expr(callee)),
            args: args.iter().map(normalize_expr).collect(),
        },
        syntax::ExprKind::Index { base, index } => NodeKind::Index {
            base: Box::new(normalize_expr(base)),
            index: Box::new(normalize_expr(index)),
        },
    };

    Node {
        kind,
        span: expr.span,
    }
}

fn chain_nodes(nodes: Vec<Node>, empty_span: Span) -> Box<Node> {
    Box::new(
        nodes
            .into_iter()
            .rfold(Node::nop(empty_span), |next, item| Node::seq(item, next)),
    )
}

#[cfg(test)]
mod tests {
    use crate::frontend::ast::BinaryOp;
    use crate::frontend::lexer::Lexer;
    use crate::frontend::parser::parse_comp_unit;
    use crate::sema::ast::{NodeKind, normalize_comp_unit, seq_iter};

    #[test]
    fn normalize_decl_groups_into_seq_of_decl_nodes() {
        let tokens = Lexer::tokenize("const int a = 1; int b = 2, c;").unwrap();
        let unit = parse_comp_unit(tokens).unwrap();
        let ast = normalize_comp_unit(&unit);
        let items = ast.iter().collect::<Vec<_>>();

        assert_eq!(items.len(), 3);
        assert!(matches!(
            items[0].kind,
            NodeKind::Decl(ref decl)
                if decl.var.name == "a"
                    && matches!(decl.var.ty, crate::sema::Type::BType { is_const: true, .. })
        ));
        assert!(matches!(
            items[1].kind,
            NodeKind::Decl(ref decl)
                if decl.var.name == "b"
                    && matches!(decl.var.ty, crate::sema::Type::BType { is_const: false, .. })
        ));
        assert!(matches!(
            items[2].kind,
            NodeKind::Decl(ref decl)
                if decl.var.name == "c" && matches!(decl.init.kind, NodeKind::Nop)
        ));
    }

    #[test]
    fn normalize_array_declarators_into_nested_types() {
        let tokens = Lexer::tokenize("const int matrix[1 + 2][4] = seed;").unwrap();
        let unit = parse_comp_unit(tokens).unwrap();
        let ast = normalize_comp_unit(&unit);
        let items = ast.iter().collect::<Vec<_>>();

        let NodeKind::Decl(decl) = &items[0].kind else {
            panic!("expected normalized declaration");
        };
        assert_eq!(decl.var.name, "matrix");
        let crate::sema::Type::Array { length, element } = &decl.var.ty else {
            panic!("expected outer array type");
        };
        assert!(matches!(
            length,
            crate::sema::ArrayLength::Expr(length)
                if matches!(
                    length.kind,
                    NodeKind::Binary {
                        op: BinaryOp::Add,
                        ..
                    }
                )
        ));
        let crate::sema::Type::Array { length, .. } = element.as_ref() else {
            panic!("expected inner array type");
        };
        assert!(matches!(
            length,
            crate::sema::ArrayLength::Expr(length)
                if matches!(length.kind, NodeKind::IntLiteral(ref value) if value == "4")
        ));
    }

    #[test]
    fn normalize_operators_into_dedicated_nodes() {
        let tokens = Lexer::tokenize("int main() { return 1 + 2; }").unwrap();
        let unit = parse_comp_unit(tokens).unwrap();
        let ast = normalize_comp_unit(&unit);
        let items = ast.iter().collect::<Vec<_>>();
        let NodeKind::FuncDef(func) = &items[0].kind else {
            panic!("expected normalized function");
        };
        let NodeKind::Block { item: body } = &func.body.kind else {
            panic!("expected normalized block");
        };
        let body_items = seq_iter(body).collect::<Vec<_>>();
        let NodeKind::Return(expr) = &body_items[0].kind else {
            panic!("expected normalized return");
        };

        let NodeKind::Binary { op, lhs, rhs } = &expr.kind else {
            panic!("expected binary expr");
        };
        assert_eq!(*op, BinaryOp::Add);
        assert!(matches!(lhs.kind, NodeKind::IntLiteral(_)));
        assert!(matches!(rhs.kind, NodeKind::IntLiteral(_)));
    }
}
