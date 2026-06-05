use std::collections::HashMap;

use crate::frontend::ast::{self as syntax, BType, BinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::sema::ast::{
    BinaryExpr, Block, BlockItem, CallExpr, CompUnit, CompUnitItem, Decl, Expr, ExprKind, FuncDecl,
    FuncDef, IfStmt, IndexExpr, InitItem, InitVal, NodeId, Stmt, StmtKind, UnaryExpr, Var,
    WhileStmt,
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

    pub fn init_attributes(&self, init: &InitVal) -> Option<&Attributes> {
        self.attributes.get(&init.id)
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

pub fn analyze_comp_unit(unit: &syntax::CompUnit) -> Result<(CompUnit, Analysis), SemanticError> {
    let mut analyzer = Analyzer::new();
    let ast = analyzer.analyze(unit)?;
    Ok((ast, analyzer.into_analysis()))
}

pub struct Analyzer {
    symbols: SymbolTable,
    attributes: HashMap<NodeId, Attributes>,
    const_symbols: HashMap<SymbolId, i64>,
    loop_depth: usize,
    next_node_id: u32,
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            attributes: HashMap::new(),
            const_symbols: HashMap::new(),
            loop_depth: 0,
            next_node_id: 0,
        }
    }

    pub fn analyze(&mut self, unit: &syntax::CompUnit) -> Result<CompUnit, SemanticError> {
        let mut items = Vec::new();
        for item in &unit.items {
            match item {
                syntax::CompUnitItem::Decl(decl) => {
                    items.extend(self.analyze_decl(decl)?.into_iter().map(CompUnitItem::Decl));
                }
                syntax::CompUnitItem::FuncDecl(func) => {
                    items.push(CompUnitItem::FuncDecl(self.analyze_func_decl(func)?));
                }
                syntax::CompUnitItem::FuncDef(func) => {
                    items.push(CompUnitItem::FuncDef(self.analyze_func_def(func)?));
                }
            }
        }
        Ok(CompUnit {
            id: self.alloc_id(),
            items,
            span: unit.span,
        })
    }

    pub fn into_analysis(self) -> Analysis {
        Analysis {
            symbols: self.symbols,
            attributes: self.attributes,
        }
    }

    fn alloc_id(&mut self) -> NodeId {
        let id = NodeId(self.next_node_id);
        self.next_node_id += 1;
        id
    }

    fn expr_attributes(&self, expr: &Expr) -> Attributes {
        self.attributes
            .get(&expr.id)
            .cloned()
            .expect("expression attributes must be recorded during analysis")
    }

    fn analyze_func_decl(&mut self, func: &syntax::FuncDecl) -> Result<FuncDecl, SemanticError> {
        let func = FuncDecl {
            id: self.alloc_id(),
            return_type: func.return_type,
            name: func.name.clone(),
            params: func
                .params
                .iter()
                .map(|param| self.analyze_param(param))
                .collect::<Result<Vec<_>, _>>()?,
            span: func.span,
        };
        self.record_function_attributes(&func);
        self.symbols.declare_function(&func, false)?;
        Ok(func)
    }

    fn analyze_func_def(&mut self, func: &syntax::FuncDef) -> Result<FuncDef, SemanticError> {
        let func_decl = FuncDecl {
            id: self.alloc_id(),
            return_type: func.decl.return_type,
            name: func.decl.name.clone(),
            params: func
                .decl
                .params
                .iter()
                .map(|param| self.analyze_param(param))
                .collect::<Result<Vec<_>, _>>()?,
            span: func.decl.span,
        };
        self.record_function_attributes(&func_decl);

        self.symbols.declare_function(&func_decl, true)?;
        self.symbols.enter_function_scope(&func_decl);
        for param in &func_decl.params {
            self.symbols.declare_param(param)?;
        }
        let body = self.analyze_block(&func.body);
        self.symbols.leave_function_scope();
        Ok(FuncDef {
            decl: func_decl,
            body: body?,
        })
    }

    fn record_function_attributes(&mut self, func: &FuncDecl) {
        for param in &func.params {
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
                    params: func.params.iter().map(|param| param.ty.clone()).collect(),
                }),
                is_lvalue: false,
                value: None,
            },
        );
    }

    fn analyze_decl(&mut self, decl: &syntax::Decl) -> Result<Vec<Decl>, SemanticError> {
        match decl {
            syntax::Decl::Const(decl) => decl
                .defs
                .iter()
                .map(|def| {
                    self.analyze_single_decl(
                        decl.btype,
                        &def.declarator,
                        true,
                        Some(&def.init),
                        def.span,
                    )
                })
                .collect(),
            syntax::Decl::Var(decl) => decl
                .defs
                .iter()
                .map(|def| {
                    self.analyze_single_decl(
                        decl.btype,
                        &def.declarator,
                        false,
                        def.init.as_ref(),
                        def.span,
                    )
                })
                .collect(),
        }
    }

    fn analyze_single_decl(
        &mut self,
        btype: BType,
        declarator: &syntax::Declarator,
        is_const: bool,
        init: Option<&syntax::InitVal>,
        span: Span,
    ) -> Result<Decl, SemanticError> {
        let id = self.alloc_id();
        let var = self.analyze_var(btype, declarator, is_const)?;
        let ty = var.ty.clone();
        self.attributes.insert(
            id,
            Attributes {
                ty: ty.clone(),
                is_lvalue: false,
                value: None,
            },
        );
        self.attributes.insert(
            var.id,
            Attributes {
                ty: ty.clone(),
                is_lvalue: false,
                value: None,
            },
        );

        let mut decl = Decl {
            id,
            var,
            init: None,
            span,
        };
        let symbol_id = self.symbols.declare_decl(&decl, ty.clone())?;
        if let Some(init) = init {
            let init = self.analyze_initval(&ty, init)?;

            if ty.is_scalar() && ty.is_const() {
                if let Some(value) = self
                    .attributes
                    .get(&init.id)
                    .and_then(|attributes| attributes.value)
                {
                    self.const_symbols.insert(symbol_id, value);
                }
            }
            decl.init = Some(init);
        }
        Ok(decl)
    }

    fn analyze_block(&mut self, block: &syntax::Block) -> Result<Block, SemanticError> {
        self.symbols.enter_block_scope();
        let result = (|| {
            let mut items = Vec::new();
            for item in &block.items {
                match item {
                    syntax::BlockItem::Decl(decl) => {
                        items.extend(self.analyze_decl(decl)?.into_iter().map(BlockItem::Decl));
                    }
                    syntax::BlockItem::Stmt(stmt) => {
                        items.push(BlockItem::Stmt(self.analyze_stmt(stmt)?));
                    }
                }
            }
            Ok(Block {
                id: self.alloc_id(),
                items,
                span: block.span,
            })
        })();
        self.symbols.leave_block_scope();
        result
    }

    fn analyze_stmt(&mut self, stmt: &syntax::Stmt) -> Result<Stmt, SemanticError> {
        let kind = match &stmt.kind {
            syntax::StmtKind::Expr(expr) => {
                if let Some(expr) = expr {
                    let expr = self.analyze_expr(expr)?;
                    StmtKind::Expr(expr)
                } else {
                    StmtKind::Nop
                }
            }
            syntax::StmtKind::Block(block) => StmtKind::Block(self.analyze_block(block)?),
            syntax::StmtKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition = self.analyze_expr(condition)?;
                let attr = self.expr_attributes(&condition);
                self.expect_condition_type(&attr.ty, condition.span)?;
                let then_branch = Box::new(self.analyze_stmt(then_branch)?);
                let else_branch = Box::new(
                    else_branch
                        .as_deref()
                        .map(|stmt| self.analyze_stmt(stmt))
                        .transpose()?
                        .unwrap_or(Stmt {
                            id: self.alloc_id(),
                            kind: StmtKind::Nop,
                            span: stmt.span,
                        }),
                );
                StmtKind::If(IfStmt {
                    condition,
                    then_branch,
                    else_branch,
                })
            }
            syntax::StmtKind::While { condition, body } => {
                let condition = self.analyze_expr(condition)?;
                let attr = self.expr_attributes(&condition);
                self.expect_condition_type(&attr.ty, condition.span)?;
                self.loop_depth += 1;
                let body = self.analyze_stmt(body);
                self.loop_depth -= 1;
                StmtKind::While(WhileStmt {
                    condition,
                    body: Box::new(body?),
                })
            }
            syntax::StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::BreakOutsideLoop,
                        span: stmt.span,
                    });
                }
                StmtKind::Break
            }
            syntax::StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::ContinueOutsideLoop,
                        span: stmt.span,
                    });
                }
                StmtKind::Continue
            }
            syntax::StmtKind::Return(expr) => {
                let return_type = self
                    .symbols
                    .current_function_return_type()
                    .expect("return must be inside a function")
                    .clone();
                if let Some(expr) = expr {
                    if return_type.is_void() {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::UnexpectedReturnValue,
                            span: stmt.span,
                        });
                    }
                    let expr = self.analyze_expr(expr)?;
                    let attr = self.expr_attributes(&expr);
                    self.expect_assignable(&return_type, &attr.ty, expr.span, "return value")?;
                    StmtKind::ReturnValue(expr)
                } else {
                    if !return_type.is_void() {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::MissingReturnValue {
                                expected: return_type,
                            },
                            span: stmt.span,
                        });
                    }
                    StmtKind::Return
                }
            }
        };

        Ok(Stmt {
            id: self.alloc_id(),
            kind,
            span: stmt.span,
        })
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
        init: &syntax::InitVal,
    ) -> Result<InitVal, SemanticError> {
        let (items, attr) = match target {
            Type::Array { element, length } => {
                let items = match init {
                    syntax::InitVal::List { items, .. } => items,
                    syntax::InitVal::Expr(expr) => {
                        let expr = self.analyze_expr(expr)?;
                        let attr = self.expr_attributes(&expr);
                        return Err(SemanticError {
                            kind: SemanticErrorKind::TypeMismatch {
                                expected: target.clone(),
                                found: attr.ty,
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
                let mut out = Vec::new();
                for _ in 0..*length {
                    if index >= items.len() {
                        push_zero_init_item(&mut out, expect_type_size(element, init.span())?);
                    } else {
                        self.consume_initval(element, items, &mut index, &mut out)?;
                    }
                }
                if let Some(extra) = items.get(index) {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::ExcessInitializerElements,
                        span: extra.span(),
                    });
                }
                (
                    out,
                    Attributes {
                        ty: target.clone(),
                        is_lvalue: false,
                        value: None,
                    },
                )
            }
            Type::Function(_) => {
                return Err(SemanticError {
                    kind: SemanticErrorKind::FunctionInitializer,
                    span: init.span(),
                });
            }
            _ => match init {
                syntax::InitVal::Expr(expr) => {
                    let expr = self.analyze_expr(expr)?;
                    let attr = self.expr_attributes(&expr);
                    self.expect_assignable(target, &attr.ty, expr.span, "initializer")?;
                    (
                        vec![InitItem::Expr(expr)],
                        Attributes {
                            ty: target.clone(),
                            is_lvalue: false,
                            value: attr.value,
                        },
                    )
                }
                syntax::InitVal::List { span, .. } => {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::InvalidScalarInitializer,
                        span: *span,
                    });
                }
            },
        };

        let analyzed = InitVal {
            id: self.alloc_id(),
            items,
            span: init.span(),
        };
        self.attributes.insert(analyzed.id, attr);
        Ok(analyzed)
    }

    fn consume_initval(
        &mut self,
        target: &Type,
        items: &[syntax::InitVal],
        index: &mut usize,
        out: &mut Vec<InitItem>,
    ) -> Result<(), SemanticError> {
        if *index >= items.len() {
            push_zero_init_item(out, expect_type_size(target, Span::default())?);
            return Ok(());
        }
        match target {
            Type::Array { element, length } => {
                if matches!(items[*index], syntax::InitVal::List { .. }) {
                    let init = self.analyze_initval(target, &items[*index])?;
                    out.extend(init.items);
                    *index += 1;
                    return Ok(());
                }
                let ArrayLength::Const(length) = length else {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::UnsizedArrayOutsideParam,
                        span: items[*index].span(),
                    });
                };
                let span = items[*index].span();
                for _ in 0..*length {
                    if *index >= items.len() {
                        push_zero_init_item(out, expect_type_size(element, span)?);
                    } else {
                        self.consume_initval(element, items, index, out)?;
                    }
                }
                Ok(())
            }
            _ => {
                let syntax::InitVal::Expr(expr) = &items[*index] else {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::InvalidScalarInitializer,
                        span: items[*index].span(),
                    });
                };
                let expr = self.analyze_expr(expr)?;
                let attr = self.expr_attributes(&expr);
                self.expect_assignable(target, &attr.ty, expr.span, "initializer")?;
                out.push(InitItem::Expr(expr));
                *index += 1;
                Ok(())
            }
        }
    }

    fn analyze_param(&mut self, param: &syntax::FuncParam) -> Result<Var, SemanticError> {
        Ok(Var {
            id: self.alloc_id(),
            ty: self.analyze_type(param.btype, &param.declarator, false, true, true)?,
            name: param.declarator.ident.name.clone(),
            span: param.span,
        })
    }

    fn analyze_var(
        &mut self,
        btype: BType,
        declarator: &syntax::Declarator,
        is_const: bool,
    ) -> Result<Var, SemanticError> {
        Ok(Var {
            id: self.alloc_id(),
            ty: self.analyze_type(btype, declarator, is_const, false, false)?,
            name: declarator.ident.name.clone(),
            span: declarator.span(),
        })
    }

    fn analyze_type(
        &mut self,
        btype: BType,
        declarator: &syntax::Declarator,
        is_const: bool,
        allow_outer_unsized_array: bool,
        in_param_context: bool,
    ) -> Result<Type, SemanticError> {
        let mut ty = Type::from_btype(btype).with_const(is_const);
        for (index, op) in declarator.ops.iter().enumerate().rev() {
            let is_outermost = index == 0;
            ty = match op {
                syntax::DeclaratorOp::Pointer { .. } => Type::Pointer(Box::new(ty)),
                syntax::DeclaratorOp::Array {
                    length: Some(length),
                    ..
                } => {
                    let length = self.analyze_expr(length)?;
                    let length = u64::try_from(self.eval_const_expr(&length, "array length")?)
                        .map_err(|_| SemanticError {
                            kind: SemanticErrorKind::InvalidArrayLength,
                            span: length.span,
                        })?;
                    Type::Array {
                        element: Box::new(ty),
                        length: ArrayLength::Const(length),
                    }
                }
                syntax::DeclaratorOp::Array { length: None, .. } => {
                    if allow_outer_unsized_array && is_outermost {
                        Type::Pointer(Box::new(ty))
                    } else {
                        return Err(SemanticError {
                            kind: if in_param_context {
                                SemanticErrorKind::InvalidArrayLengthOmission
                            } else {
                                SemanticErrorKind::UnsizedArrayOutsideParam
                            },
                            span: declarator.span(),
                        });
                    }
                }
            };
        }
        Ok(ty)
    }

    fn analyze_expr(&mut self, expr: &syntax::Expr) -> Result<Expr, SemanticError> {
        let (kind, attr) = match &expr.kind {
            syntax::ExprKind::Identifier(name) => {
                let resolved = self.symbols.resolve_symbol(name, expr.span)?;
                (
                    ExprKind::Identifier(name.clone()),
                    Attributes {
                        ty: resolved.symbol.ty,
                        is_lvalue: !matches!(resolved.symbol.kind, SymbolKind::Function),
                        value: if matches!(resolved.symbol.kind, SymbolKind::Constant) {
                            self.const_symbols.get(&resolved.id).copied()
                        } else {
                            None
                        },
                    },
                )
            }
            syntax::ExprKind::IntLiteral(value) => (
                ExprKind::IntLiteral(value.clone()),
                Attributes {
                    ty: Type::int(),
                    is_lvalue: false,
                    value: Some(parse_int_literal(value, expr.span)?),
                },
            ),
            syntax::ExprKind::BoolLiteral(value) => (
                ExprKind::BoolLiteral(*value),
                Attributes {
                    ty: Type::bool(),
                    is_lvalue: false,
                    value: Some(i64::from(*value)),
                },
            ),
            syntax::ExprKind::Unary { op, operand } => {
                let operand = self.analyze_expr(operand)?;
                let operand_attr = self.expr_attributes(&operand);
                let (ty, is_lvalue) = match op {
                    UnaryOp::Positive | UnaryOp::Negative => {
                        if !operand_attr.ty.is_scalar() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: *op,
                                    found: operand_attr.ty,
                                },
                                span: operand.span,
                            });
                        }
                        (Type::int(), false)
                    }
                    UnaryOp::Not => {
                        self.expect_condition_type(&operand_attr.ty, operand.span)?;
                        (Type::bool(), false)
                    }
                    UnaryOp::AddressOf => {
                        if !operand_attr.is_lvalue {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand {
                                    op: *op,
                                    found: operand_attr.ty,
                                },
                                span: operand.span,
                            });
                        }
                        (Type::Pointer(Box::new(operand_attr.ty)), false)
                    }
                    UnaryOp::Deref => match operand_attr.ty {
                        Type::Pointer(pointee) => (*pointee, true),
                        found => {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidUnaryOperand { op: *op, found },
                                span: operand.span,
                            });
                        }
                    },
                };
                let value = match op {
                    UnaryOp::Positive => operand_attr.value,
                    UnaryOp::Negative => operand_attr.value.and_then(|value| value.checked_neg()),
                    UnaryOp::Not => operand_attr.value.map(|value| i64::from(value == 0)),
                    UnaryOp::AddressOf => None,
                    UnaryOp::Deref => None,
                };
                (
                    ExprKind::Unary(UnaryExpr {
                        op: *op,
                        operand: Box::new(operand),
                    }),
                    Attributes {
                        ty,
                        is_lvalue,
                        value,
                    },
                )
            }
            syntax::ExprKind::Binary { op, lhs, rhs } => {
                let lhs = self.analyze_expr(lhs)?;
                let lhs_attr = self.expr_attributes(&lhs);
                let rhs = self.analyze_expr(rhs)?;
                let rhs_attr = self.expr_attributes(&rhs);
                let attr = match op {
                    BinaryOp::Comma => Attributes {
                        ty: rhs_attr.ty.clone(),
                        is_lvalue: rhs_attr.is_lvalue,
                        value: rhs_attr.value,
                    },
                    BinaryOp::Assign => {
                        if !lhs_attr.is_lvalue {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidAssignmentTarget,
                                span: lhs.span,
                            });
                        }
                        if lhs_attr.ty.is_const() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::AssignToImmutable {
                                    name: match &lhs.kind {
                                        ExprKind::Identifier(name) => name.clone(),
                                        _ => "<temporary>".into(),
                                    },
                                },
                                span: lhs.span,
                            });
                        }
                        self.expect_assignable(&lhs_attr.ty, &rhs_attr.ty, rhs.span, "assignment")?;
                        Attributes {
                            ty: lhs_attr.ty.clone(),
                            is_lvalue: true,
                            value: rhs_attr.value,
                        }
                    }
                    BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Rem
                    | BinaryOp::Add
                    | BinaryOp::Sub => {
                        if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                            let value = lhs_attr.value.zip(rhs_attr.value).and_then(
                                |(lhs, rhs)| match op {
                                    BinaryOp::Mul => lhs.checked_mul(rhs),
                                    BinaryOp::Div => lhs.checked_div(rhs),
                                    BinaryOp::Rem => lhs.checked_rem(rhs),
                                    BinaryOp::Add => lhs.checked_add(rhs),
                                    BinaryOp::Sub => lhs.checked_sub(rhs),
                                    _ => unreachable!(),
                                },
                            );
                            Attributes {
                                ty: Type::int(),
                                is_lvalue: false,
                                value,
                            }
                        } else {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidBinaryOperands {
                                    op: *op,
                                    lhs: lhs_attr.ty,
                                    rhs: rhs_attr.ty,
                                },
                                span: expr.span,
                            });
                        }
                    }
                    BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                        if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                            let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                                i64::from(match op {
                                    BinaryOp::Less => lhs < rhs,
                                    BinaryOp::LessEq => lhs <= rhs,
                                    BinaryOp::Greater => lhs > rhs,
                                    BinaryOp::GreaterEq => lhs >= rhs,
                                    _ => unreachable!(),
                                })
                            });
                            Attributes {
                                ty: Type::bool(),
                                is_lvalue: false,
                                value,
                            }
                        } else {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidBinaryOperands {
                                    op: *op,
                                    lhs: lhs_attr.ty,
                                    rhs: rhs_attr.ty,
                                },
                                span: expr.span,
                            });
                        }
                    }
                    BinaryOp::Equal | BinaryOp::NotEqual => {
                        if lhs_attr.ty.can_implicitly_convert_to(&rhs_attr.ty)
                            || rhs_attr.ty.can_implicitly_convert_to(&lhs_attr.ty)
                        {
                            let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                                i64::from(match op {
                                    BinaryOp::Equal => lhs == rhs,
                                    BinaryOp::NotEqual => lhs != rhs,
                                    _ => unreachable!(),
                                })
                            });
                            Attributes {
                                ty: Type::bool(),
                                is_lvalue: false,
                                value,
                            }
                        } else {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidBinaryOperands {
                                    op: *op,
                                    lhs: lhs_attr.ty,
                                    rhs: rhs_attr.ty,
                                },
                                span: expr.span,
                            });
                        }
                    }
                    BinaryOp::LogicalAnd | BinaryOp::LogicalOr => {
                        if lhs_attr.ty.is_scalar() && rhs_attr.ty.is_scalar() {
                            let value = lhs_attr.value.zip(rhs_attr.value).map(|(lhs, rhs)| {
                                i64::from(match op {
                                    BinaryOp::LogicalAnd => lhs != 0 && rhs != 0,
                                    BinaryOp::LogicalOr => lhs != 0 || rhs != 0,
                                    _ => unreachable!(),
                                })
                            });
                            Attributes {
                                ty: Type::bool(),
                                is_lvalue: false,
                                value,
                            }
                        } else {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::InvalidBinaryOperands {
                                    op: *op,
                                    lhs: lhs_attr.ty,
                                    rhs: rhs_attr.ty,
                                },
                                span: expr.span,
                            });
                        }
                    }
                };
                (
                    ExprKind::Binary(BinaryExpr {
                        op: *op,
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    }),
                    attr,
                )
            }
            syntax::ExprKind::Call { callee, args } => {
                let callee = self.analyze_expr(callee)?;
                let callee_attr = self.expr_attributes(&callee);
                let mut analyzed_args = Vec::with_capacity(args.len());
                for arg in args {
                    let arg = self.analyze_expr(arg)?;
                    analyzed_args.push(arg);
                }
                let attr = match callee_attr.ty {
                    Type::Function(signature) => {
                        if signature.params.len() != analyzed_args.len() {
                            return Err(SemanticError {
                                kind: SemanticErrorKind::ArgumentCountMismatch {
                                    expected: signature.params.len(),
                                    found: analyzed_args.len(),
                                },
                                span: expr.span,
                            });
                        }
                        for (arg, expected_ty) in analyzed_args.iter().zip(signature.params.iter())
                        {
                            let arg_attr = self.expr_attributes(arg);
                            self.expect_assignable(
                                expected_ty,
                                &arg_attr.ty,
                                arg.span,
                                "argument",
                            )?;
                        }
                        Attributes {
                            ty: *signature.return_type,
                            is_lvalue: false,
                            value: None,
                        }
                    }
                    found => {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::NotCallable { found },
                            span: callee.span,
                        });
                    }
                };
                (
                    ExprKind::Call(CallExpr {
                        callee: Box::new(callee),
                        args: analyzed_args,
                    }),
                    attr,
                )
            }
            syntax::ExprKind::Index { base, index } => {
                let base = self.analyze_expr(base)?;
                let base_attr = self.expr_attributes(&base);
                let index = self.analyze_expr(index)?;
                let index_attr = self.expr_attributes(&index);
                if !index_attr.ty.is_scalar() {
                    return Err(SemanticError {
                        kind: SemanticErrorKind::TypeMismatch {
                            expected: Type::int(),
                            found: index_attr.ty,
                            context: "array index",
                        },
                        span: index.span,
                    });
                }
                let ty = match base_attr.ty {
                    Type::Array { element, .. } | Type::Pointer(element) => *element,
                    found => {
                        return Err(SemanticError {
                            kind: SemanticErrorKind::InvalidIndexBase { found },
                            span: base.span,
                        });
                    }
                };
                (
                    ExprKind::Index(IndexExpr {
                        base: Box::new(base),
                        index: Box::new(index),
                    }),
                    Attributes {
                        ty,
                        is_lvalue: true,
                        value: None,
                    },
                )
            }
        };

        let analyzed = Expr {
            id: self.alloc_id(),
            kind,
            span: expr.span,
        };
        self.attributes.insert(analyzed.id, attr);
        Ok(analyzed)
    }

    fn eval_const_expr(
        &mut self,
        expr: &Expr,
        context: &'static str,
    ) -> Result<i64, SemanticError> {
        let attr = self.expr_attributes(expr);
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
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

fn expect_type_size(ty: &Type, span: Span) -> Result<usize, SemanticError> {
    ty.size().ok_or(SemanticError {
        kind: SemanticErrorKind::UnsizedArrayOutsideParam,
        span,
    })
}

fn push_zero_init_item(items: &mut Vec<InitItem>, size: usize) {
    if size == 0 {
        return;
    }
    match items.last_mut() {
        Some(InitItem::Zero(previous)) => *previous += size,
        _ => items.push(InitItem::Zero(size)),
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
