use crate::frontend::ast::{BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::ast::{Node, NodeKind, lower_comp_unit};
use crate::sema::visitor::{AstVisitor, default_visit};
use crate::sema::{SemanticError, SemanticErrorKind, SymbolKind, SymbolTable, Type};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeValue {
    pub ty: Type,
    pub is_lvalue: bool,
}

pub fn analyze_comp_unit(
    unit: &crate::frontend::ast::CompUnit,
) -> Result<SymbolTable, SemanticError> {
    let ast = lower_comp_unit(unit);
    let mut checker = Checker::new();
    checker.visit(&ast)?;
    Ok(checker.symbols)
}

pub struct Checker {
    symbols: SymbolTable,
    loop_depth: usize,
}

impl Checker {
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            loop_depth: 0,
        }
    }

    fn is_nop(&self, node: &Node) -> bool {
        matches!(node.kind, NodeKind::Nop)
    }

    fn expect_assignable(
        &self,
        expected: &Type,
        found: &Type,
        span: Span,
        context: &'static str,
    ) -> Result<(), SemanticError> {
        if found.can_implicitly_convert_to(expected) {
            Ok(())
        } else {
            Err(SemanticError {
                kind: SemanticErrorKind::TypeMismatch {
                    expected: expected.clone(),
                    found: found.clone(),
                    context,
                },
                span,
            })
        }
    }

    fn expect_condition_type(&self, ty: &Type, span: Span) -> Result<(), SemanticError> {
        if ty.is_scalar() {
            Ok(())
        } else {
            Err(SemanticError {
                kind: SemanticErrorKind::TypeMismatch {
                    expected: Type::bool(),
                    found: ty.clone(),
                    context: "condition",
                },
                span,
            })
        }
    }
}

impl Default for Checker {
    fn default() -> Self {
        Self::new()
    }
}

impl AstVisitor for Checker {
    type Error = SemanticError;
    type Output = Option<NodeValue>;

    fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
        match &node.kind {
            NodeKind::FuncDef(func) => {
                self.symbols.declare_function(func)?;
                self.symbols.enter_function_scope(func);
                for param in &func.params {
                    self.visit(param)?;
                }
                let result = self.visit(func.body.as_ref());
                self.symbols.leave_function_scope();
                result?;
                Ok(None)
            }
            NodeKind::Decl(decl) => {
                self.symbols.declare_decl(decl)?;
                if !self.is_nop(&decl.init) {
                    let init_ty = self
                        .visit(decl.init.as_ref())?
                        .expect("initializer must have a type")
                        .ty;
                    self.expect_assignable(
                        &Type::from_btype(decl.btype),
                        &init_ty,
                        decl.init.span,
                        "initializer",
                    )?;
                }
                Ok(None)
            }
            NodeKind::Param(param) => {
                self.symbols.declare_param(param)?;
                Ok(None)
            }
            NodeKind::Block { item } => {
                self.symbols.enter_block_scope();
                let result = self.visit(item);
                self.symbols.leave_block_scope();
                result?;
                Ok(None)
            }
            NodeKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition_ty = self
                    .visit(condition)?
                    .expect("if condition must have a type")
                    .ty;
                self.expect_condition_type(&condition_ty, condition.span)?;
                self.visit(then_branch)?;
                self.visit(else_branch)?;
                Ok(None)
            }
            NodeKind::While { condition, body } => {
                let condition_ty = self
                    .visit(condition)?
                    .expect("while condition must have a type");
                self.expect_condition_type(&condition_ty.ty, condition.span)?;
                self.loop_depth += 1;
                let result = self.visit(body).map(|_| None);
                self.loop_depth -= 1;
                result
            }
            NodeKind::Break => {
                if self.loop_depth == 0 {
                    Err(SemanticError {
                        kind: SemanticErrorKind::BreakOutsideLoop,
                        span: node.span,
                    })
                } else {
                    Ok(None)
                }
            }
            NodeKind::Continue => {
                if self.loop_depth == 0 {
                    Err(SemanticError {
                        kind: SemanticErrorKind::ContinueOutsideLoop,
                        span: node.span,
                    })
                } else {
                    Ok(None)
                }
            }
            NodeKind::Return(expr) => {
                let return_type = self
                    .symbols
                    .current_function_return_type()
                    .expect("return must be inside a function")
                    .clone();
                match self.is_nop(expr) {
                    true if return_type.is_void() => Ok(None),
                    false if return_type.is_void() => Err(SemanticError {
                        kind: SemanticErrorKind::UnexpectedReturnValue,
                        span: node.span,
                    }),
                    true => Err(SemanticError {
                        kind: SemanticErrorKind::MissingReturnValue {
                            expected: return_type,
                        },
                        span: node.span,
                    }),
                    false => {
                        let found = self.visit(expr)?.expect("return value must have a type").ty;
                        self.expect_assignable(&return_type, &found, expr.span, "return value")?;
                        Ok(None)
                    }
                }
            }
            NodeKind::Identifier(name) => {
                let resolved = self.symbols.resolve_symbol(name, node.span)?;
                Ok(Some(NodeValue {
                    ty: resolved.symbol.ty,
                    is_lvalue: !matches!(resolved.symbol.kind, SymbolKind::Function),
                }))
            }
            NodeKind::IntLiteral(_) => Ok(Some(NodeValue {
                ty: Type::int(),
                is_lvalue: false,
            })),
            NodeKind::BoolLiteral(_) => Ok(Some(NodeValue {
                ty: Type::bool(),
                is_lvalue: false,
            })),
            NodeKind::Unary { op, operand } => {
                let operand_ty = self
                    .visit(operand)?
                    .expect("unary operand must have a type");
                let ty = match op {
                    UnaryOp::Positive | UnaryOp::Negative => {
                        if !operand_ty.ty.is_scalar() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: *op,
                                    found: operand_ty.ty,
                                },
                                span: operand.span,
                            });
                        }
                        Type::int()
                    }
                    UnaryOp::Not => {
                        self.expect_condition_type(&operand_ty.ty, operand.span)?;
                        Type::bool()
                    }
                };
                Ok(Some(NodeValue {
                    ty,
                    is_lvalue: false,
                }))
            }
            NodeKind::Binary { op, lhs, rhs } => match op {
                BinaryOp::Comma => {
                    self.visit(lhs)?;
                    self.visit(rhs)
                }
                BinaryOp::Assign => {
                    let lhs_value = self.visit(lhs)?;
                    let lhs_value = lhs_value.expect("assignment lhs must have a type");
                    if !lhs_value.is_lvalue {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::InvalidAssignmentTarget,
                            span: lhs.span,
                        });
                    }
                    let lhs_ty = lhs_value.ty;
                    if lhs_ty.is_const() {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::AssignToImmutable {
                                name: match &lhs.kind {
                                    NodeKind::Identifier(name) => name.clone(),
                                    _ => "<temporary>".into(),
                                },
                            },
                            span: lhs.span,
                        });
                    }
                    let rhs_ty = self
                        .visit(rhs)?
                        .expect("assignment rhs must have a type")
                        .ty;
                    self.expect_assignable(&lhs_ty, &rhs_ty, rhs.span, "assignment")?;
                    Ok(Some(NodeValue {
                        ty: lhs_ty,
                        is_lvalue: true,
                    }))
                }
                BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem | BinaryOp::Add | BinaryOp::Sub => {
                    let lhs_ty = self.visit(lhs)?.expect("binary lhs must have a type").ty;
                    let rhs_ty = self.visit(rhs)?.expect("binary rhs must have a type").ty;
                    if lhs_ty.is_scalar() && rhs_ty.is_scalar() {
                        Ok(Some(NodeValue {
                            ty: Type::int(),
                            is_lvalue: false,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_ty,
                                rhs: rhs_ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                    let lhs_ty = self.visit(lhs)?.expect("binary lhs must have a type").ty;
                    let rhs_ty = self.visit(rhs)?.expect("binary rhs must have a type").ty;
                    if lhs_ty.is_scalar() && rhs_ty.is_scalar() {
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_ty,
                                rhs: rhs_ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::Equal | BinaryOp::NotEqual => {
                    let lhs_ty = self.visit(lhs)?.expect("binary lhs must have a type").ty;
                    let rhs_ty = self.visit(rhs)?.expect("binary rhs must have a type").ty;
                    if lhs_ty.can_implicitly_convert_to(&rhs_ty)
                        || rhs_ty.can_implicitly_convert_to(&lhs_ty)
                    {
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_ty,
                                rhs: rhs_ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::LogicalAnd | BinaryOp::LogicalOr => {
                    let lhs_ty = self.visit(lhs)?.expect("binary lhs must have a type").ty;
                    let rhs_ty = self.visit(rhs)?.expect("binary rhs must have a type").ty;
                    if lhs_ty.is_scalar() && rhs_ty.is_scalar() {
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_ty,
                                rhs: rhs_ty,
                            },
                            span: node.span,
                        })
                    }
                }
            },
            NodeKind::Call { callee, args } => {
                let callee_ty = self.visit(callee)?.expect("callee must have a type").ty;
                match callee_ty {
                    Type::Function(signature) => {
                        if signature.params.len() != args.len() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::ArgumentCountMismatch {
                                    expected: signature.params.len(),
                                    found: args.len(),
                                },
                                span: node.span,
                            });
                        }
                        for (arg, expected_ty) in args.iter().zip(signature.params.iter()) {
                            let arg_ty = self.visit(arg)?.expect("argument must have a type").ty;
                            self.expect_assignable(expected_ty, &arg_ty, arg.span, "argument")?;
                        }
                        Ok(Some(NodeValue {
                            ty: *signature.return_type,
                            is_lvalue: false,
                        }))
                    }
                    found => Err(SemanticError {
                        kind: SemanticErrorKind::NotCallable { found },
                        span: callee.span,
                    }),
                }
            }
            NodeKind::Index { base, index } => {
                let base_ty = self.visit(base)?.expect("index base must have a type").ty;
                let index_ty = self
                    .visit(index)?
                    .expect("index expression must have a type");
                if !index_ty.ty.is_scalar() {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::TypeMismatch {
                            expected: Type::int(),
                            found: index_ty.ty,
                            context: "array index",
                        },
                        span: index.span,
                    });
                }
                let ty = match base_ty {
                    Type::Array { element, .. } => *element,
                    found => {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::InvalidIndexBase { found },
                            span: base.span,
                        });
                    }
                };
                Ok(Some(NodeValue {
                    ty,
                    is_lvalue: true,
                }))
            }
            _ => default_visit(self, node),
        }
    }
}
