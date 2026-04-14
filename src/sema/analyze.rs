use crate::frontend::ast::{BinaryOp, CompUnit, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::ast::{Node, NodeKind, normalize_comp_unit};
use crate::sema::visitor::{AstVisitor, default_visit};
use crate::sema::{ArrayLength, SemanticError, SemanticErrorKind, SymbolKind, SymbolTable, Type};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeValue {
    pub ty: Type,
    pub is_lvalue: bool,
    pub value: Option<i64>,
}

pub fn analyze_comp_unit(unit: &CompUnit) -> Result<SymbolTable, SemanticError> {
    let ast = normalize_comp_unit(unit);
    let mut analyzer = Analyzer::new();
    analyzer.visit(&ast)?;
    Ok(analyzer.symbols)
}

pub struct Analyzer {
    symbols: SymbolTable,
    loop_depth: usize,
}

impl Analyzer {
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

    fn eval_const_expr(
        &mut self,
        node: &Node,
        context: &'static str,
    ) -> Result<i64, SemanticError> {
        let value = self
            .visit(node)?
            .expect("constant expression must have a type");
        if !value.ty.is_scalar() {
            return Err(SemanticError {
                kind: SemanticErrorKind::TypeMismatch {
                    expected: Type::int(),
                    found: value.ty,
                    context,
                },
                span: node.span,
            });
        }
        if let Some(value) = value.value {
            Ok(value)
        } else {
            Err(SemanticError {
                kind: SemanticErrorKind::NonConstantExpression { context },
                span: node.span,
            })
        }
    }

    fn resolve_decl_type(&mut self, ty: &Type, span: Span) -> Result<Type, SemanticError> {
        self.resolve_type(ty, span, false, false)
    }

    fn resolve_param_type(&mut self, ty: &Type, span: Span) -> Result<Type, SemanticError> {
        self.resolve_type(ty, span, true, true)
    }

    fn resolve_type(
        &mut self,
        ty: &Type,
        span: Span,
        allow_outer_unsized_array: bool,
        in_param_context: bool,
    ) -> Result<Type, SemanticError> {
        match ty {
            Type::Pointer(pointee) => Ok(Type::Pointer(Box::new(self.resolve_type(
                pointee,
                span,
                false,
                in_param_context,
            )?))),
            Type::Array { element, length } => {
                let element =
                    Box::new(self.resolve_type(element, span, false, in_param_context)?);
                match length {
                    ArrayLength::Omitted => {
                        if allow_outer_unsized_array {
                            Ok(Type::Pointer(element))
                        } else {
                            Err(SemanticError {
                                kind: if in_param_context {
                                    SemanticErrorKind::InvalidArrayLengthOmission
                                } else {
                                    SemanticErrorKind::UnsizedArrayOutsideParam
                                },
                                span,
                            })
                        }
                    }
                    ArrayLength::Expr(length) => Ok(Type::Array {
                        element,
                        length: ArrayLength::Const(
                            u64::try_from(self.eval_const_expr(&length, "array length")?).map_err(
                                |_| SemanticError {
                                    kind: SemanticErrorKind::InvalidArrayLength,
                                    span: length.span,
                                },
                            )?,
                        ),
                    }),
                    ArrayLength::Const(length) => Ok(Type::Array {
                        element,
                        length: ArrayLength::Const(*length),
                    }),
                }
            }
            Type::BType { kind, is_const } => Ok(Type::BType {
                kind: *kind,
                is_const: *is_const,
            }),
            Type::Function(function) => Ok(Type::Function(function.clone())),
        }
    }
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl AstVisitor for Analyzer {
    type Error = SemanticError;
    type Output = Option<NodeValue>;

    fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
        match &node.kind {
            NodeKind::FuncDef(func) => {
                let mut resolved_func = func.clone();
                for param in &mut resolved_func.params {
                    param.ty = self.resolve_param_type(&param.ty, param.span)?;
                }

                self.symbols.declare_function(&resolved_func)?;
                self.symbols.enter_function_scope(&resolved_func);
                for param in &resolved_func.params {
                    self.symbols.declare_param(param)?;
                }
                let result = self.visit(func.body.as_ref());
                self.symbols.leave_function_scope();
                result?;
                Ok(None)
            }
            NodeKind::Decl(decl) => {
                let resolved_ty = self.resolve_decl_type(&decl.var.ty, decl.var.span)?;
                self.symbols.declare_decl(decl, resolved_ty.clone())?;
                if !self.is_nop(&decl.init) {
                    let init_ty = self
                        .visit(decl.init.as_ref())?
                        .expect("initializer must have a type")
                        .ty;
                    self.expect_assignable(&resolved_ty, &init_ty, decl.init.span, "initializer")?;
                }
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
                    value: None,
                }))
            }
            NodeKind::IntLiteral(value) => Ok(Some(NodeValue {
                ty: Type::int(),
                is_lvalue: false,
                value: value.parse().ok(),
            })),
            NodeKind::BoolLiteral(value) => Ok(Some(NodeValue {
                ty: Type::bool(),
                is_lvalue: false,
                value: Some(i64::from(*value)),
            })),
            NodeKind::Unary { op, operand } => {
                let operand_value = self
                    .visit(operand)?
                    .expect("unary operand must have a type");
                let ty = match op {
                    UnaryOp::Positive | UnaryOp::Negative => {
                        if !operand_value.ty.is_scalar() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: *op,
                                    found: operand_value.ty,
                                },
                                span: operand.span,
                            });
                        }
                        Type::int()
                    }
                    UnaryOp::Not => {
                        self.expect_condition_type(&operand_value.ty, operand.span)?;
                        Type::bool()
                    }
                };
                let value = match op {
                    UnaryOp::Positive => operand_value.value,
                    UnaryOp::Negative => operand_value.value.and_then(|value| value.checked_neg()),
                    UnaryOp::Not => operand_value.value.map(|value| i64::from(value == 0)),
                };
                Ok(Some(NodeValue {
                    ty,
                    is_lvalue: false,
                    value,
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
                        value: None,
                    }))
                }
                BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem | BinaryOp::Add | BinaryOp::Sub => {
                    let lhs_value = self.visit(lhs)?.expect("binary lhs must have a type");
                    let rhs_value = self.visit(rhs)?.expect("binary rhs must have a type");
                    if lhs_value.ty.is_scalar() && rhs_value.ty.is_scalar() {
                        let value = match op {
                            BinaryOp::Mul => lhs_value
                                .value
                                .zip(rhs_value.value)
                                .and_then(|(lhs, rhs)| lhs.checked_mul(rhs)),
                            BinaryOp::Div => lhs_value
                                .value
                                .zip(rhs_value.value)
                                .and_then(|(lhs, rhs)| lhs.checked_div(rhs)),
                            BinaryOp::Rem => lhs_value
                                .value
                                .zip(rhs_value.value)
                                .and_then(|(lhs, rhs)| lhs.checked_rem(rhs)),
                            BinaryOp::Add => lhs_value
                                .value
                                .zip(rhs_value.value)
                                .and_then(|(lhs, rhs)| lhs.checked_add(rhs)),
                            BinaryOp::Sub => lhs_value
                                .value
                                .zip(rhs_value.value)
                                .and_then(|(lhs, rhs)| lhs.checked_sub(rhs)),
                            _ => unreachable!(),
                        };
                        Ok(Some(NodeValue {
                            ty: Type::int(),
                            is_lvalue: false,
                            value,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_value.ty,
                                rhs: rhs_value.ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                    let lhs_value = self.visit(lhs)?.expect("binary lhs must have a type");
                    let rhs_value = self.visit(rhs)?.expect("binary rhs must have a type");
                    if lhs_value.ty.is_scalar() && rhs_value.ty.is_scalar() {
                        let value = lhs_value.value.zip(rhs_value.value).map(|(lhs, rhs)| {
                            i64::from(match op {
                                BinaryOp::Less => lhs < rhs,
                                BinaryOp::LessEq => lhs <= rhs,
                                BinaryOp::Greater => lhs > rhs,
                                BinaryOp::GreaterEq => lhs >= rhs,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_value.ty,
                                rhs: rhs_value.ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::Equal | BinaryOp::NotEqual => {
                    let lhs_value = self.visit(lhs)?.expect("binary lhs must have a type");
                    let rhs_value = self.visit(rhs)?.expect("binary rhs must have a type");
                    if lhs_value.ty.can_implicitly_convert_to(&rhs_value.ty)
                        || rhs_value.ty.can_implicitly_convert_to(&lhs_value.ty)
                    {
                        let value = lhs_value.value.zip(rhs_value.value).map(|(lhs, rhs)| {
                            i64::from(match op {
                                BinaryOp::Equal => lhs == rhs,
                                BinaryOp::NotEqual => lhs != rhs,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_value.ty,
                                rhs: rhs_value.ty,
                            },
                            span: node.span,
                        })
                    }
                }
                BinaryOp::LogicalAnd | BinaryOp::LogicalOr => {
                    let lhs_value = self.visit(lhs)?.expect("binary lhs must have a type");
                    let rhs_value = self.visit(rhs)?.expect("binary rhs must have a type");
                    if lhs_value.ty.is_scalar() && rhs_value.ty.is_scalar() {
                        let value = lhs_value.value.zip(rhs_value.value).map(|(lhs, rhs)| {
                            i64::from(match op {
                                BinaryOp::LogicalAnd => lhs != 0 && rhs != 0,
                                BinaryOp::LogicalOr => lhs != 0 || rhs != 0,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Some(NodeValue {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        }))
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: *op,
                                lhs: lhs_value.ty,
                                rhs: rhs_value.ty,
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
                            value: None,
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
                    Type::Array { element, .. } | Type::Pointer(element) => *element,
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
                    value: None,
                }))
            }
            _ => default_visit(self, node),
        }
    }
}
