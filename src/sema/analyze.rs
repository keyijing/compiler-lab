use std::collections::HashMap;

use crate::frontend::ast::{BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::ast::{
    Block, BlockItem, CompUnit, CompUnitItem, Decl, Expr, ExprKind, FuncDecl, FuncDef, InitVal,
    NodeId, Stmt, StmtKind, Var,
};
use crate::sema::{
    ArrayLength, FunctionType, SemanticError, SemanticErrorKind, SymbolId, SymbolKind, SymbolTable,
    Type,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attributes {
    pub ty: Type,
    pub is_lvalue: bool,
    pub value: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub symbols: SymbolTable,
    attributes: HashMap<NodeId, Attributes>,
}

impl Analysis {
    pub fn expr_attributes(&self, expr: &Expr) -> Option<&Attributes> {
        self.attributes.get(&expr.id)
    }

    pub fn resolved_decl_type(&self, decl: &Decl) -> Option<&Type> {
        self.attributes
            .get(&decl.id)
            .map(|attributes| &attributes.ty)
    }

    pub fn resolved_var_type(&self, var: &Var) -> Option<&Type> {
        self.attributes
            .get(&var.id)
            .map(|attributes| &attributes.ty)
    }

    pub fn resolved_function_type(&self, func: &FuncDecl) -> Option<&FunctionType> {
        match &self.attributes.get(&func.id)?.ty {
            Type::Function(signature) => Some(signature),
            _ => None,
        }
    }
}

pub fn analyze_normalized_comp_unit(ast: &CompUnit) -> Result<Analysis, SemanticError> {
    let mut analyzer = Analyzer::new();
    analyzer.analyze(ast)?;
    Ok(analyzer.into_analysis())
}

pub struct Analyzer {
    symbols: SymbolTable,
    attributes: HashMap<NodeId, Attributes>,
    const_symbols: HashMap<SymbolId, i64>,
    loop_depth: usize,
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            attributes: HashMap::new(),
            const_symbols: HashMap::new(),
            loop_depth: 0,
        }
    }

    pub fn analyze(&mut self, unit: &CompUnit) -> Result<(), SemanticError> {
        for item in &unit.items {
            self.analyze_item(item)?;
        }
        Ok(())
    }

    pub fn into_analysis(self) -> Analysis {
        Analysis {
            symbols: self.symbols,
            attributes: self.attributes,
        }
    }

    pub fn analyze_expr(&mut self, expr: &Expr) -> Result<Attributes, SemanticError> {
        let attr = match &expr.kind {
            ExprKind::Identifier(name) => {
                let resolved = self.symbols.resolve_symbol(name, expr.span)?;
                Ok(Attributes {
                    ty: resolved.symbol.ty,
                    is_lvalue: !matches!(resolved.symbol.kind, SymbolKind::Function),
                    value: if matches!(resolved.symbol.kind, SymbolKind::Constant) {
                        self.const_symbols.get(&resolved.id).copied()
                    } else {
                        None
                    },
                })
            }
            ExprKind::IntLiteral(value) => Ok(Attributes {
                ty: Type::int(),
                is_lvalue: false,
                value: Some(parse_int_literal(value, expr.span)?),
            }),
            ExprKind::BoolLiteral(value) => Ok(Attributes {
                ty: Type::bool(),
                is_lvalue: false,
                value: Some(i64::from(*value)),
            }),
            ExprKind::Unary(unary) => {
                let operand_attr = self.analyze_expr(&unary.operand)?;
                let (ty, is_lvalue) = match unary.op {
                    UnaryOp::Positive | UnaryOp::Negative => {
                        if !operand_attr.ty.is_scalar() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: unary.op,
                                    found: operand_attr.ty,
                                },
                                span: unary.operand.span,
                            });
                        }
                        (Type::int(), false)
                    }
                    UnaryOp::Not => {
                        self.expect_condition_type(&operand_attr.ty, unary.operand.span)?;
                        (Type::bool(), false)
                    }
                    UnaryOp::Deref => match operand_attr.ty {
                        Type::Pointer(pointee) => (*pointee, true),
                        found => {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: unary.op,
                                    found,
                                },
                                span: unary.operand.span,
                            });
                        }
                    },
                };
                let value = match unary.op {
                    UnaryOp::Positive => operand_attr.value,
                    UnaryOp::Negative => operand_attr.value.and_then(|value| value.checked_neg()),
                    UnaryOp::Not => operand_attr.value.map(|value| i64::from(value == 0)),
                    UnaryOp::Deref => None,
                };
                Ok(Attributes {
                    ty,
                    is_lvalue,
                    value,
                })
            }
            ExprKind::Binary(binary) => match binary.op {
                BinaryOp::Comma => {
                    self.analyze_expr(&binary.lhs)?;
                    self.analyze_expr(&binary.rhs)
                }
                BinaryOp::Assign => {
                    let lhs_attr = self.analyze_expr(&binary.lhs)?;
                    if !lhs_attr.is_lvalue {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::InvalidAssignmentTarget,
                            span: binary.lhs.span,
                        });
                    }
                    if lhs_attr.ty.is_const() {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::AssignToImmutable {
                                name: match &binary.lhs.kind {
                                    ExprKind::Identifier(name) => name.clone(),
                                    _ => "<temporary>".into(),
                                },
                            },
                            span: binary.lhs.span,
                        });
                    }
                    let rhs_ty = self.analyze_expr(&binary.rhs)?.ty;
                    self.expect_assignable(&lhs_attr.ty, &rhs_ty, binary.rhs.span, "assignment")?;
                    Ok(Attributes {
                        ty: lhs_attr.ty,
                        is_lvalue: true,
                        value: None,
                    })
                }
                BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem | BinaryOp::Add | BinaryOp::Sub => {
                    let lhs_attr = self.analyze_expr(&binary.lhs)?;
                    let rhs_attr = self.analyze_expr(&binary.rhs)?;
                    if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                        let value =
                            lhs_attr.value.zip(rhs_attr.value).and_then(
                                |(lhs, rhs)| match binary.op {
                                    BinaryOp::Mul => lhs.checked_mul(rhs),
                                    BinaryOp::Div => lhs.checked_div(rhs),
                                    BinaryOp::Rem => lhs.checked_rem(rhs),
                                    BinaryOp::Add => lhs.checked_add(rhs),
                                    BinaryOp::Sub => lhs.checked_sub(rhs),
                                    _ => unreachable!(),
                                },
                            );
                        Ok(Attributes {
                            ty: Type::int(),
                            is_lvalue: false,
                            value,
                        })
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: binary.op,
                                lhs: lhs_attr.ty,
                                rhs: rhs_attr.ty,
                            },
                            span: expr.span,
                        })
                    }
                }
                BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                    let lhs_attr = self.analyze_expr(&binary.lhs)?;
                    let rhs_attr = self.analyze_expr(&binary.rhs)?;
                    if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                        let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                            i64::from(match binary.op {
                                BinaryOp::Less => lhs < rhs,
                                BinaryOp::LessEq => lhs <= rhs,
                                BinaryOp::Greater => lhs > rhs,
                                BinaryOp::GreaterEq => lhs >= rhs,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Attributes {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        })
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: binary.op,
                                lhs: lhs_attr.ty,
                                rhs: rhs_attr.ty,
                            },
                            span: expr.span,
                        })
                    }
                }
                BinaryOp::Equal | BinaryOp::NotEqual => {
                    let lhs_attr = self.analyze_expr(&binary.lhs)?;
                    let rhs_attr = self.analyze_expr(&binary.rhs)?;
                    if lhs_attr.ty.can_implicitly_convert_to(&rhs_attr.ty)
                        || rhs_attr.ty.can_implicitly_convert_to(&lhs_attr.ty)
                    {
                        let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                            i64::from(match binary.op {
                                BinaryOp::Equal => lhs == rhs,
                                BinaryOp::NotEqual => lhs != rhs,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Attributes {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        })
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: binary.op,
                                lhs: lhs_attr.ty,
                                rhs: rhs_attr.ty,
                            },
                            span: expr.span,
                        })
                    }
                }
                BinaryOp::LogicalAnd | BinaryOp::LogicalOr => {
                    let lhs_attr = self.analyze_expr(&binary.lhs)?;
                    let rhs_attr = self.analyze_expr(&binary.rhs)?;
                    if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                        let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                            i64::from(match binary.op {
                                BinaryOp::LogicalAnd => lhs != 0 && rhs != 0,
                                BinaryOp::LogicalOr => lhs != 0 || rhs != 0,
                                _ => unreachable!(),
                            })
                        });
                        Ok(Attributes {
                            ty: Type::bool(),
                            is_lvalue: false,
                            value,
                        })
                    } else {
                        Err(SemanticError {
                            kind: SemanticErrorKind::InvalidBinaryOperands {
                                op: binary.op,
                                lhs: lhs_attr.ty,
                                rhs: rhs_attr.ty,
                            },
                            span: expr.span,
                        })
                    }
                }
            },
            ExprKind::Call(call) => {
                let callee_ty = self.analyze_expr(&call.callee)?.ty;
                match callee_ty {
                    Type::Function(signature) => {
                        if signature.params.len() != call.args.len() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::ArgumentCountMismatch {
                                    expected: signature.params.len(),
                                    found: call.args.len(),
                                },
                                span: expr.span,
                            });
                        }
                        for (arg, expected_ty) in call.args.iter().zip(signature.params.iter()) {
                            let arg_ty = self.analyze_expr(arg)?.ty;
                            self.expect_assignable(expected_ty, &arg_ty, arg.span, "argument")?;
                        }
                        Ok(Attributes {
                            ty: *signature.return_type,
                            is_lvalue: false,
                            value: None,
                        })
                    }
                    found => Err(SemanticError {
                        kind: SemanticErrorKind::NotCallable { found },
                        span: call.callee.span,
                    }),
                }
            }
            ExprKind::Index(index) => {
                let base_ty = self.analyze_expr(&index.base)?.ty;
                let index_attr = self.analyze_expr(&index.index)?;
                if !index_attr.ty.is_scalar() {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::TypeMismatch {
                            expected: Type::int(),
                            found: index_attr.ty,
                            context: "array index",
                        },
                        span: index.index.span,
                    });
                }
                let ty = match base_ty {
                    Type::Array { element, .. } | Type::Pointer(element) => *element,
                    found => {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::InvalidIndexBase { found },
                            span: index.base.span,
                        });
                    }
                };
                Ok(Attributes {
                    ty,
                    is_lvalue: true,
                    value: None,
                })
            }
        }?;
        self.attributes.insert(expr.id, attr.clone());
        Ok(attr)
    }

    fn analyze_item(&mut self, item: &CompUnitItem) -> Result<(), SemanticError> {
        match item {
            CompUnitItem::Decl(decl) => self.analyze_decl(decl),
            CompUnitItem::FuncDecl(func) => self.analyze_func_decl(func),
            CompUnitItem::FuncDef(func) => self.analyze_func_def(func),
        }
    }

    fn analyze_func_decl(&mut self, func: &FuncDecl) -> Result<(), SemanticError> {
        let resolved_func = self.resolve_func_signature(func)?;
        self.symbols.declare_function(&resolved_func, false)?;
        Ok(())
    }

    fn analyze_func_def(&mut self, func: &FuncDef) -> Result<(), SemanticError> {
        let resolved_decl = self.resolve_func_signature(&func.decl)?;

        self.symbols.declare_function(&resolved_decl, true)?;
        self.symbols.enter_function_scope(&resolved_decl);
        for param in &resolved_decl.params {
            self.symbols.declare_param(param)?;
        }
        let result = self.analyze_block(&func.body);
        self.symbols.leave_function_scope();
        result
    }

    fn resolve_func_signature(&mut self, func: &FuncDecl) -> Result<FuncDecl, SemanticError> {
        let mut resolved_func = func.clone();
        for param in &mut resolved_func.params {
            param.ty = self.resolve_param_type(&param.ty, param.span)?;
            self.attributes.insert(
                param.id,
                Attributes {
                    ty: param.ty.clone(),
                    is_lvalue: false,
                    value: None,
                },
            );
        }
        self.attributes.insert(
            func.id,
            Attributes {
                ty: Type::Function(FunctionType {
                    return_type: Box::new(Type::from_btype(func.return_type)),
                    params: resolved_func
                        .params
                        .iter()
                        .map(|param| param.ty.clone())
                        .collect(),
                }),
                is_lvalue: false,
                value: None,
            },
        );
        Ok(resolved_func)
    }

    fn analyze_decl(&mut self, decl: &Decl) -> Result<(), SemanticError> {
        let resolved_ty = self.resolve_decl_type(&decl.var.ty, decl.var.span)?;
        self.attributes.insert(
            decl.id,
            Attributes {
                ty: resolved_ty.clone(),
                is_lvalue: false,
                value: None,
            },
        );
        self.attributes.insert(
            decl.var.id,
            Attributes {
                ty: resolved_ty.clone(),
                is_lvalue: false,
                value: None,
            },
        );
        let symbol_id = self.symbols.declare_decl(decl, resolved_ty.clone())?;
        if let Some(init) = decl.init.as_ref() {
            let value = self.analyze_initval(&resolved_ty, init)?;

            if resolved_ty.is_scalar() && resolved_ty.is_const() {
                if let Some(value) = value {
                    self.const_symbols.insert(symbol_id, value);
                }
            }
        }
        Ok(())
    }

    fn analyze_block(&mut self, block: &Block) -> Result<(), SemanticError> {
        self.symbols.enter_block_scope();
        let result = (|| {
            for item in &block.items {
                self.analyze_block_item(item)?;
            }
            Ok(())
        })();
        self.symbols.leave_block_scope();
        result
    }

    fn analyze_block_item(&mut self, item: &BlockItem) -> Result<(), SemanticError> {
        match item {
            BlockItem::Decl(decl) => self.analyze_decl(decl),
            BlockItem::Stmt(stmt) => self.analyze_stmt(stmt),
        }
    }

    fn analyze_stmt(&mut self, stmt: &Stmt) -> Result<(), SemanticError> {
        match &stmt.kind {
            StmtKind::Nop => Ok(()),
            StmtKind::Expr(expr) => self.analyze_expr(expr).map(|_| ()),
            StmtKind::Block(block) => self.analyze_block(block),
            StmtKind::If(branch) => {
                let condition_ty = self.analyze_expr(&branch.condition)?.ty;
                self.expect_condition_type(&condition_ty, branch.condition.span)?;
                self.analyze_stmt(&branch.then_branch)?;
                self.analyze_stmt(&branch.else_branch)?;
                Ok(())
            }
            StmtKind::While(loop_stmt) => {
                let condition_ty = self.analyze_expr(&loop_stmt.condition)?.ty;
                self.expect_condition_type(&condition_ty, loop_stmt.condition.span)?;
                self.loop_depth += 1;
                let result = self.analyze_stmt(&loop_stmt.body);
                self.loop_depth -= 1;
                result
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    Err(SemanticError {
                        kind: SemanticErrorKind::BreakOutsideLoop,
                        span: stmt.span,
                    })
                } else {
                    Ok(())
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    Err(SemanticError {
                        kind: SemanticErrorKind::ContinueOutsideLoop,
                        span: stmt.span,
                    })
                } else {
                    Ok(())
                }
            }
            StmtKind::Return => {
                let return_type = self
                    .symbols
                    .current_function_return_type()
                    .expect("return must be inside a function")
                    .clone();
                if return_type.is_void() {
                    Ok(())
                } else {
                    Err(SemanticError {
                        kind: SemanticErrorKind::MissingReturnValue {
                            expected: return_type,
                        },
                        span: stmt.span,
                    })
                }
            }
            StmtKind::ReturnValue(expr) => {
                let return_type = self
                    .symbols
                    .current_function_return_type()
                    .expect("return must be inside a function")
                    .clone();
                if return_type.is_void() {
                    Err(SemanticError {
                        kind: SemanticErrorKind::UnexpectedReturnValue,
                        span: stmt.span,
                    })
                } else {
                    let found = self.analyze_expr(expr)?.ty;
                    self.expect_assignable(&return_type, &found, expr.span, "return value")?;
                    Ok(())
                }
            }
        }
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

    fn analyze_initval(
        &mut self,
        target: &Type,
        init: &InitVal,
    ) -> Result<Option<i64>, SemanticError> {
        match target {
            Type::Array { element, length } => {
                let items = match init {
                    InitVal::List { items, .. } => items,
                    InitVal::Expr(expr) => {
                        let found = self.analyze_expr(expr)?.ty;
                        return Err(SemanticError {
                            kind: SemanticErrorKind::TypeMismatch {
                                expected: target.clone(),
                                found,
                                context: "initializer",
                            },
                            span: init.span(),
                        });
                    }
                };
                let ArrayLength::Const(length) = length else {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::UnsizedArrayOutsideParam,
                        span: init.span(),
                    });
                };
                let mut index = 0;
                for _ in 0..*length {
                    if index >= items.len() {
                        break;
                    }
                    self.consume_initval(element, items, &mut index)?;
                }
                if let Some(extra) = items.get(index) {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::ExcessInitializerElements,
                        span: extra.span(),
                    });
                }
                Ok(None)
            }
            Type::Function(_) => Err(SemanticError {
                kind: SemanticErrorKind::FunctionInitializer,
                span: init.span(),
            }),
            _ => match init {
                InitVal::Expr(expr) => {
                    let attr = self.analyze_expr(expr)?;
                    self.expect_assignable(target, &attr.ty, expr.span, "initializer")?;
                    Ok(attr.value)
                }
                InitVal::List { span, .. } => Err(SemanticError {
                    kind: SemanticErrorKind::InvalidScalarInitializer,
                    span: *span,
                }),
            },
        }
    }

    fn consume_initval(
        &mut self,
        target: &Type,
        items: &[InitVal],
        index: &mut usize,
    ) -> Result<(), SemanticError> {
        if *index >= items.len() {
            return Ok(());
        }
        match target {
            Type::Array { element, length } => {
                if matches!(items[*index], InitVal::List { .. }) {
                    self.analyze_initval(target, &items[*index])?;
                    *index += 1;
                    return Ok(());
                }
                let ArrayLength::Const(length) = length else {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::UnsizedArrayOutsideParam,
                        span: items[*index].span(),
                    });
                };
                for _ in 0..*length {
                    if *index >= items.len() {
                        break;
                    }
                    self.consume_initval(element, items, index)?;
                }
                Ok(())
            }
            _ => {
                self.analyze_initval(target, &items[*index])?;
                *index += 1;
                Ok(())
            }
        }
    }

    fn eval_const_expr(
        &mut self,
        expr: &Expr,
        context: &'static str,
    ) -> Result<i64, SemanticError> {
        let attr = self.analyze_expr(expr)?;
        if !attr.ty.is_scalar() {
            return Err(SemanticError {
                kind: SemanticErrorKind::TypeMismatch {
                    expected: Type::int(),
                    found: attr.ty,
                    context,
                },
                span: expr.span,
            });
        }
        if let Some(value) = attr.value {
            Ok(value)
        } else {
            Err(SemanticError {
                kind: SemanticErrorKind::NonConstantExpression { context },
                span: expr.span,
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
                            u64::try_from(self.eval_const_expr(length, "array length")?).map_err(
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

fn parse_int_literal(literal: &str, span: Span) -> Result<i64, SemanticError> {
    let (digits, radix) = if let Some(digits) = literal
        .strip_prefix("0x")
        .or_else(|| literal.strip_prefix("0X"))
    {
        (digits, 16)
    } else if literal.len() > 1 && literal.starts_with('0') {
        (&literal[1..], 8)
    } else {
        (literal, 10)
    };

    i64::from_str_radix(digits, radix).map_err(|_| SemanticError {
        kind: SemanticErrorKind::InvalidIntegerLiteral,
        span,
    })
}
