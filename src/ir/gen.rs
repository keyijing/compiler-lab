use std::collections::HashMap;

use koopa::back::KoopaGenerator;
use koopa::ir::builder_traits::{
    BasicBlockBuilder, GlobalInstBuilder, LocalInstBuilder, ValueBuilder,
};
use koopa::ir::{BasicBlock, Function, Program, Type as IrType, Value};

use crate::frontend::ast::{BTypeKind, BinaryOp as AstBinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::ir::error::IrError;
use crate::sema::{
    Analysis, ArrayLength, Block, BlockItem, CompUnit as SemaCompUnit, CompUnitItem, Decl, Expr,
    ExprKind, FuncDef, FunctionType, Stmt, StmtKind, Type,
};

pub fn generate_program_with_analysis(
    root: &SemaCompUnit,
    analysis: Analysis,
) -> Result<Program, IrError> {
    IrGenerator::new(analysis).generate(root)
}

pub fn generate_koopa_text(program: &Program) -> Result<String, IrError> {
    let mut generator = KoopaGenerator::new(Vec::new());
    generator.generate_on(program)?;
    Ok(String::from_utf8_lossy(&generator.writer()).into_owned())
}

#[derive(Clone, Copy)]
enum Binding {
    Function { func: Function },
    Place { ptr: Value },
}

#[derive(Clone)]
struct SymbolBinding {
    ty: Type,
    binding: Binding,
}

#[derive(Clone, Copy)]
struct LoopContext {
    continue_bb: BasicBlock,
    break_bb: BasicBlock,
}

struct TypedValue {
    ty: Type,
    value: Value,
}

struct TypedPlace {
    ty: Type,
    ptr: Value,
}

struct FunctionCallee {
    signature: FunctionType,
    function: Function,
}

struct IrGenerator {
    analysis: Analysis,
    program: Program,
    globals: HashMap<String, SymbolBinding>,
    scopes: Vec<HashMap<String, SymbolBinding>>,
    current_function: Option<Function>,
    current_return_type: Option<Type>,
    current_bb: Option<BasicBlock>,
    loop_stack: Vec<LoopContext>,
    next_bb_id: usize,
}

impl IrGenerator {
    fn new(analysis: Analysis) -> Self {
        Self {
            analysis,
            program: Program::new(),
            globals: HashMap::new(),
            scopes: Vec::new(),
            current_function: None,
            current_return_type: None,
            current_bb: None,
            loop_stack: Vec::new(),
            next_bb_id: 0,
        }
    }

    fn generate(mut self, root: &SemaCompUnit) -> Result<Program, IrError> {
        for item in &root.items {
            if let CompUnitItem::FuncDef(func) = item {
                self.declare_function(func)?;
            }
        }

        for item in &root.items {
            if let CompUnitItem::Decl(decl) = item {
                self.lower_global_decl(decl)?;
            }
        }

        for item in &root.items {
            if let CompUnitItem::FuncDef(func) = item {
                self.lower_function(func)?;
            }
        }

        Ok(self.program)
    }

    fn declare_function(&mut self, func: &FuncDef) -> Result<(), IrError> {
        let params = func
            .params
            .iter()
            .map(|param| {
                let ty = self.resolve_param_type(&param.ty, param.span)?;
                Ok((Some(format!("@{}", param.name)), self.lower_type(&ty)?))
            })
            .collect::<Result<Vec<_>, IrError>>()?;
        let ret_ty = self.lower_type(&Type::from_btype(func.return_type))?;
        let handle =
            self.program
                .new_func_def_with_param_names(format!("@{}", func.name), params, ret_ty);
        self.globals.insert(
            func.name.clone(),
            SymbolBinding {
                ty: Type::Function(crate::sema::FunctionType {
                    return_type: Box::new(Type::from_btype(func.return_type)),
                    params: func
                        .params
                        .iter()
                        .map(|param| self.resolve_param_type(&param.ty, param.span))
                        .collect::<Result<Vec<_>, IrError>>()?,
                }),
                binding: Binding::Function { func: handle },
            },
        );
        Ok(())
    }

    fn lower_global_decl(&mut self, decl: &Decl) -> Result<(), IrError> {
        let ty = self.resolve_decl_type(&decl.var.ty, decl.var.span)?;
        let ir_ty = self.lower_type(&ty)?;
        let init = if let Some(init) = decl.init.as_ref() {
            let value = self.const_expr_value(init, "global initializer")?;
            self.program.new_value().integer(to_i32(value, init.span)?)
        } else {
            self.program.new_value().zero_init(ir_ty)
        };
        let alloc = self.program.new_value().global_alloc(init);
        self.program
            .set_value_name(alloc, Some(format!("@{}", decl.var.name)));
        self.globals.insert(
            decl.var.name.clone(),
            SymbolBinding {
                ty: ty.clone(),
                binding: Binding::Place { ptr: alloc },
            },
        );
        Ok(())
    }

    fn lower_function(&mut self, func: &FuncDef) -> Result<(), IrError> {
        let Some(binding) = self.globals.get(&func.name) else {
            return Err(IrError::lowering(
                format!("unknown function `{}`", func.name),
                Some(func.span),
            ));
        };
        let Binding::Function { func: handle } = binding.binding else {
            return Err(IrError::lowering(
                format!("`{}` is not a function", func.name),
                Some(func.span),
            ));
        };

        self.current_function = Some(handle);
        self.current_return_type = Some(Type::from_btype(func.return_type));
        self.current_bb = None;
        self.loop_stack.clear();
        self.scopes.clear();
        self.scopes.push(self.globals.clone());

        let entry = self.new_bb("entry")?;
        self.append_bb(entry);
        self.current_bb = Some(entry);
        self.enter_scope();

        let params = self.with_current_func(|data| data.params().to_vec());
        for (param_value, param) in params.iter().copied().zip(func.params.iter()) {
            let ty = self.resolve_param_type(&param.ty, param.span)?;
            let ir_ty = self.lower_type(&ty)?;
            let slot = self.emit_inst(|data| Ok(data.dfg_mut().new_value().alloc(ir_ty)))?;
            self.with_current_func(|data| {
                data.dfg_mut()
                    .set_value_name(slot, Some(format!("%{}", param.name)));
            });
            self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(param_value, slot)))?;
            self.bind_local(
                param.name.clone(),
                SymbolBinding {
                    ty,
                    binding: Binding::Place { ptr: slot },
                },
            );
        }

        self.lower_block(&func.body)?;

        if self.current_bb.is_some() {
            match self
                .current_return_type
                .as_ref()
                .expect("return type must exist")
            {
                ty if ty.is_void() => {
                    self.emit_terminator(|data| data.dfg_mut().new_value().ret(None))?;
                }
                _ => {
                    let zero = self.int_const(0)?;
                    self.emit_terminator(|data| data.dfg_mut().new_value().ret(Some(zero)))?;
                }
            }
        }

        self.leave_scope();
        self.current_function = None;
        self.current_return_type = None;
        self.current_bb = None;
        self.scopes.clear();
        Ok(())
    }

    fn lower_block(&mut self, block: &Block) -> Result<(), IrError> {
        self.enter_scope();
        let result = (|| {
            for item in &block.items {
                self.lower_block_item(item)?;
            }
            Ok(())
        })();
        self.leave_scope();
        result
    }

    fn lower_block_item(&mut self, item: &BlockItem) -> Result<(), IrError> {
        match item {
            BlockItem::Decl(decl) => self.lower_local_decl(decl),
            BlockItem::Stmt(stmt) => self.lower_stmt(stmt),
        }
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> Result<(), IrError> {
        if self.current_bb.is_none() {
            return Ok(());
        }
        match &stmt.kind {
            StmtKind::Nop => Ok(()),
            StmtKind::Expr(expr) => self.lower_discarded_expr(expr),
            StmtKind::Block(block) => self.lower_block(block),
            StmtKind::If(branch) => {
                self.lower_if(&branch.condition, &branch.then_branch, &branch.else_branch)
            }
            StmtKind::While(loop_stmt) => self.lower_while(&loop_stmt.condition, &loop_stmt.body),
            StmtKind::Break => {
                let Some(loop_ctx) = self.loop_stack.last().copied() else {
                    return Err(IrError::lowering(
                        "`break` used outside loop",
                        Some(stmt.span),
                    ));
                };
                self.emit_terminator(|data| data.dfg_mut().new_value().jump(loop_ctx.break_bb))?;
                Ok(())
            }
            StmtKind::Continue => {
                let Some(loop_ctx) = self.loop_stack.last().copied() else {
                    return Err(IrError::lowering(
                        "`continue` used outside loop",
                        Some(stmt.span),
                    ));
                };
                self.emit_terminator(|data| data.dfg_mut().new_value().jump(loop_ctx.continue_bb))?;
                Ok(())
            }
            StmtKind::Return => self.lower_return(None, stmt.span),
            StmtKind::ReturnValue(expr) => self.lower_return(Some(expr), stmt.span),
        }
    }

    fn lower_local_decl(&mut self, decl: &Decl) -> Result<(), IrError> {
        let ty = self.resolve_decl_type(&decl.var.ty, decl.var.span)?;
        let ir_ty = self.lower_type(&ty)?;
        let slot = self.emit_inst(|data| Ok(data.dfg_mut().new_value().alloc(ir_ty)))?;
        self.with_current_func(|data| {
            data.dfg_mut()
                .set_value_name(slot, Some(format!("%{}", decl.var.name)));
        });

        if let Some(init_expr) = decl.init.as_ref() {
            let init = self.lower_value(init_expr)?;
            self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(init.value, slot)))?;
        }

        self.bind_local(
            decl.var.name.clone(),
            SymbolBinding {
                ty,
                binding: Binding::Place { ptr: slot },
            },
        );
        Ok(())
    }

    fn lower_if(
        &mut self,
        condition: &Expr,
        then_branch: &Stmt,
        else_branch: &Stmt,
    ) -> Result<(), IrError> {
        let then_bb = self.new_named_bb("if.then")?;
        let else_bb = self.new_named_bb("if.else")?;
        let end_bb = self.new_named_bb("if.end")?;
        self.append_bb(then_bb);
        self.append_bb(else_bb);
        self.append_bb(end_bb);

        self.lower_condition(condition, then_bb, else_bb)?;

        self.current_bb = Some(then_bb);
        self.lower_stmt(then_branch)?;
        if self.current_bb.is_some() {
            self.emit_terminator(|data| data.dfg_mut().new_value().jump(end_bb))?;
        }

        self.current_bb = Some(else_bb);
        self.lower_stmt(else_branch)?;
        if self.current_bb.is_some() {
            self.emit_terminator(|data| data.dfg_mut().new_value().jump(end_bb))?;
        }

        self.current_bb = Some(end_bb);
        Ok(())
    }

    fn lower_while(&mut self, condition: &Expr, body: &Stmt) -> Result<(), IrError> {
        let cond_bb = self.new_named_bb("while.cond")?;
        let body_bb = self.new_named_bb("while.body")?;
        let end_bb = self.new_named_bb("while.end")?;
        self.append_bb(cond_bb);
        self.append_bb(body_bb);
        self.append_bb(end_bb);

        self.emit_terminator(|data| data.dfg_mut().new_value().jump(cond_bb))?;

        self.current_bb = Some(cond_bb);
        self.lower_condition(condition, body_bb, end_bb)?;

        self.loop_stack.push(LoopContext {
            continue_bb: cond_bb,
            break_bb: end_bb,
        });
        self.current_bb = Some(body_bb);
        self.lower_stmt(body)?;
        if self.current_bb.is_some() {
            self.emit_terminator(|data| data.dfg_mut().new_value().jump(cond_bb))?;
        }
        self.loop_stack.pop();

        self.current_bb = Some(end_bb);
        Ok(())
    }

    fn lower_return(&mut self, expr: Option<&Expr>, span: Span) -> Result<(), IrError> {
        let ret_ty = self
            .current_return_type
            .as_ref()
            .expect("return type must exist")
            .clone();
        let Some(expr) = expr else {
            self.emit_terminator(|data| data.dfg_mut().new_value().ret(None))?;
            return Ok(());
        };
        let value = self.lower_value(expr)?;
        if ret_ty.is_void() {
            return Err(IrError::lowering(
                "void function cannot return a value",
                Some(span),
            ));
        }
        self.emit_terminator(|data| data.dfg_mut().new_value().ret(Some(value.value)))?;
        Ok(())
    }

    fn lower_condition(
        &mut self,
        expr: &Expr,
        true_bb: BasicBlock,
        false_bb: BasicBlock,
    ) -> Result<(), IrError> {
        match &expr.kind {
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::LogicalAnd => {
                let rhs_bb = self.new_named_bb("land.rhs")?;
                self.append_bb(rhs_bb);
                self.lower_condition(&binary.lhs, rhs_bb, false_bb)?;
                self.current_bb = Some(rhs_bb);
                self.lower_condition(&binary.rhs, true_bb, false_bb)
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::LogicalOr => {
                let rhs_bb = self.new_named_bb("lor.rhs")?;
                self.append_bb(rhs_bb);
                self.lower_condition(&binary.lhs, true_bb, rhs_bb)?;
                self.current_bb = Some(rhs_bb);
                self.lower_condition(&binary.rhs, true_bb, false_bb)
            }
            _ => {
                let cond = self.lower_value(expr)?;
                self.emit_terminator(|data| {
                    data.dfg_mut()
                        .new_value()
                        .branch(cond.value, true_bb, false_bb)
                })
            }
        }
    }

    fn lower_discarded_expr(&mut self, expr: &Expr) -> Result<(), IrError> {
        if let ExprKind::Identifier(_) = &expr.kind {
            return Ok(());
        }
        self.lower_value(expr)?;
        Ok(())
    }

    fn lower_value(&mut self, expr: &Expr) -> Result<TypedValue, IrError> {
        match &expr.kind {
            ExprKind::Identifier(name) => {
                let place = self.lower_identifier_place(name, expr.span)?;
                self.materialize_place(place, expr.span)
            }
            ExprKind::IntLiteral(value) => Ok(TypedValue {
                ty: Type::int(),
                value: self.int_const(parse_i32(value, expr.span)?)?,
            }),
            ExprKind::BoolLiteral(value) => Ok(TypedValue {
                ty: Type::bool(),
                value: self.int_const(i32::from(*value))?,
            }),
            ExprKind::Unary(unary) => self.lower_unary_value(unary.op, &unary.operand, expr.span),
            ExprKind::Binary(binary) => {
                self.lower_binary_value(binary.op, &binary.lhs, &binary.rhs, expr.span)
            }
            ExprKind::Call(call) => self.lower_call_value(&call.callee, &call.args, expr.span),
            ExprKind::Index(index) => {
                let place = self.lower_index_place(&index.base, &index.index, expr.span)?;
                self.materialize_place(place, expr.span)
            }
        }
    }

    fn lower_place(&mut self, expr: &Expr) -> Result<TypedPlace, IrError> {
        match &expr.kind {
            ExprKind::Identifier(name) => self.lower_identifier_place(name, expr.span),
            ExprKind::Unary(unary) if unary.op == UnaryOp::Deref => {
                self.lower_deref_place(&unary.operand, expr.span)
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::Assign => {
                self.lower_assignment_place(&binary.lhs, &binary.rhs)
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::Comma => {
                self.lower_discarded_expr(&binary.lhs)?;
                self.lower_place(&binary.rhs)
            }
            ExprKind::Index(index) => self.lower_index_place(&index.base, &index.index, expr.span),
            _ => Err(IrError::lowering(
                "expression is not an lvalue",
                Some(expr.span),
            )),
        }
    }

    fn lower_identifier_place(&self, name: &str, span: Span) -> Result<TypedPlace, IrError> {
        let Some(symbol) = self.lookup(name) else {
            return Err(IrError::lowering(
                format!("unknown symbol `{name}`"),
                Some(span),
            ));
        };
        match symbol.binding {
            Binding::Function { .. } => {
                Err(IrError::lowering("function is not an lvalue", Some(span)))
            }
            Binding::Place { ptr } => Ok(TypedPlace {
                ty: symbol.ty.clone(),
                ptr,
            }),
        }
    }

    fn lower_function_callee(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<FunctionCallee, IrError> {
        match &expr.kind {
            ExprKind::Identifier(name) => {
                let Some(symbol) = self.lookup(name) else {
                    return Err(IrError::lowering(
                        format!("unknown symbol `{name}`"),
                        Some(expr.span),
                    ));
                };
                let Binding::Function { func } = symbol.binding else {
                    return Err(IrError::lowering(
                        "call target is not a function",
                        Some(span),
                    ));
                };
                let Type::Function(signature) = symbol.ty.clone() else {
                    return Err(IrError::lowering(
                        "call target has invalid type",
                        Some(span),
                    ));
                };
                Ok(FunctionCallee {
                    signature,
                    function: func,
                })
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::Comma => {
                self.lower_discarded_expr(&binary.lhs)?;
                self.lower_function_callee(&binary.rhs, span)
            }
            _ => Err(IrError::lowering(
                "call target is not a function",
                Some(span),
            )),
        }
    }

    fn lower_deref_place(&mut self, operand: &Expr, span: Span) -> Result<TypedPlace, IrError> {
        let operand = self.lower_value(operand)?;
        let ty = match operand.ty {
            Type::Pointer(pointee) => *pointee,
            ty => {
                return Err(IrError::lowering(
                    format!("operator `*` cannot be applied to `{ty}`"),
                    Some(span),
                ));
            }
        };
        Ok(TypedPlace {
            ty,
            ptr: operand.value,
        })
    }

    fn lower_unary_value(
        &mut self,
        op: UnaryOp,
        operand: &Expr,
        span: Span,
    ) -> Result<TypedValue, IrError> {
        if op == UnaryOp::Deref {
            let place = self.lower_deref_place(operand, span)?;
            return self.materialize_place(place, span);
        }

        let operand = self.lower_value(operand)?;
        let result = match op {
            UnaryOp::Positive => operand.value,
            UnaryOp::Negative => {
                let zero = self.int_const(0)?;
                self.emit_inst(|data| {
                    Ok(data.dfg_mut().new_value().binary(
                        koopa::ir::BinaryOp::Sub,
                        zero,
                        operand.value,
                    ))
                })?
            }
            UnaryOp::Not => {
                let zero = self.int_const(0)?;
                self.emit_inst(|data| {
                    Ok(data.dfg_mut().new_value().binary(
                        koopa::ir::BinaryOp::Eq,
                        operand.value,
                        zero,
                    ))
                })?
            }
            UnaryOp::Deref => unreachable!("dereference is handled before rvalue materialization"),
        };
        Ok(TypedValue {
            ty: match op {
                UnaryOp::Not => Type::bool(),
                UnaryOp::Deref => unreachable!("dereference is handled before result typing"),
                _ => Type::int(),
            },
            value: result,
        })
    }

    fn lower_binary_value(
        &mut self,
        op: AstBinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
    ) -> Result<TypedValue, IrError> {
        match op {
            AstBinaryOp::Comma => {
                self.lower_discarded_expr(lhs)?;
                self.lower_value(rhs)
            }
            AstBinaryOp::Assign => {
                let place = self.lower_assignment_place(lhs, rhs)?;
                self.materialize_place(place, span)
            }
            AstBinaryOp::LogicalAnd | AstBinaryOp::LogicalOr => {
                self.lower_logical_value(op, lhs, rhs)
            }
            AstBinaryOp::Mul
            | AstBinaryOp::Div
            | AstBinaryOp::Rem
            | AstBinaryOp::Add
            | AstBinaryOp::Sub
            | AstBinaryOp::Less
            | AstBinaryOp::LessEq
            | AstBinaryOp::Greater
            | AstBinaryOp::GreaterEq
            | AstBinaryOp::Equal
            | AstBinaryOp::NotEqual => {
                let lhs = self.lower_value(lhs)?;
                let rhs = self.lower_value(rhs)?;
                let value = self.emit_inst(|data| {
                    Ok(data
                        .dfg_mut()
                        .new_value()
                        .binary(map_binary_op(op), lhs.value, rhs.value))
                })?;
                Ok(TypedValue {
                    ty: match op {
                        AstBinaryOp::Less
                        | AstBinaryOp::LessEq
                        | AstBinaryOp::Greater
                        | AstBinaryOp::GreaterEq
                        | AstBinaryOp::Equal
                        | AstBinaryOp::NotEqual => Type::bool(),
                        _ => Type::int(),
                    },
                    value,
                })
            }
        }
    }

    fn lower_assignment_place(&mut self, lhs: &Expr, rhs: &Expr) -> Result<TypedPlace, IrError> {
        let place = self
            .lower_place(lhs)
            .map_err(|_| IrError::lowering("assignment target is not an lvalue", Some(lhs.span)))?;
        let rhs = self.lower_value(rhs)?;
        self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(rhs.value, place.ptr)))?;
        Ok(place)
    }

    fn lower_logical_value(
        &mut self,
        op: AstBinaryOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<TypedValue, IrError> {
        let result_slot =
            self.emit_inst(|data| Ok(data.dfg_mut().new_value().alloc(IrType::get_i32())))?;
        let rhs_bb = self.new_named_bb("logic.rhs")?;
        let true_bb = self.new_named_bb("logic.true")?;
        let false_bb = self.new_named_bb("logic.false")?;
        let end_bb = self.new_named_bb("logic.end")?;
        self.append_bb(rhs_bb);
        self.append_bb(true_bb);
        self.append_bb(false_bb);
        self.append_bb(end_bb);

        match op {
            AstBinaryOp::LogicalAnd => self.lower_condition(lhs, rhs_bb, false_bb)?,
            AstBinaryOp::LogicalOr => self.lower_condition(lhs, true_bb, rhs_bb)?,
            _ => unreachable!(),
        }

        self.current_bb = Some(rhs_bb);
        self.lower_condition(rhs, true_bb, false_bb)?;

        self.current_bb = Some(true_bb);
        let one = self.int_const(1)?;
        self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(one, result_slot)))?;
        self.emit_terminator(|data| data.dfg_mut().new_value().jump(end_bb))?;

        self.current_bb = Some(false_bb);
        let zero = self.int_const(0)?;
        self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(zero, result_slot)))?;
        self.emit_terminator(|data| data.dfg_mut().new_value().jump(end_bb))?;

        self.current_bb = Some(end_bb);
        let value = self.emit_inst(|data| Ok(data.dfg_mut().new_value().load(result_slot)))?;
        Ok(TypedValue {
            ty: Type::bool(),
            value,
        })
    }

    fn lower_call_value(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
    ) -> Result<TypedValue, IrError> {
        let callee = self.lower_function_callee(callee, span)?;
        let mut lowered_args = Vec::with_capacity(args.len());
        for arg in args {
            lowered_args.push(self.lower_value(arg)?.value);
        }
        let value = self.emit_inst(|data| {
            Ok(data
                .dfg_mut()
                .new_value()
                .call(callee.function, lowered_args))
        })?;
        Ok(TypedValue {
            ty: *callee.signature.return_type,
            value,
        })
    }

    fn lower_index_place(
        &mut self,
        base: &Expr,
        index: &Expr,
        span: Span,
    ) -> Result<TypedPlace, IrError> {
        let base_ty = self
            .analysis
            .attributes(base)
            .map(|attributes| attributes.ty.clone())
            .ok_or_else(|| IrError::lowering("missing expression type", Some(base.span)))?;
        match base_ty {
            Type::Array { element, .. } => {
                let base = self.lower_place(base)?;
                let index = self.lower_value(index)?;
                let ptr = self.emit_inst(|data| {
                    Ok(data
                        .dfg_mut()
                        .new_value()
                        .get_elem_ptr(base.ptr, index.value))
                })?;
                Ok(TypedPlace { ty: *element, ptr })
            }
            Type::Pointer(pointee) => {
                let base = self.lower_value(base)?;
                let index = self.lower_value(index)?;
                let ptr = self.emit_inst(|data| {
                    Ok(data.dfg_mut().new_value().get_ptr(base.value, index.value))
                })?;
                Ok(TypedPlace { ty: *pointee, ptr })
            }
            ty => Err(IrError::lowering(
                format!("cannot index value of type `{ty}`"),
                Some(span),
            )),
        }
    }

    fn materialize_place(&mut self, place: TypedPlace, span: Span) -> Result<TypedValue, IrError> {
        let value = match &place.ty {
            Type::Array { .. } => {
                let zero = self.int_const(0)?;
                self.emit_inst(|data| Ok(data.dfg_mut().new_value().get_elem_ptr(place.ptr, zero)))?
            }
            Type::Function(_) => {
                return Err(IrError::lowering(
                    "function value cannot be materialized as rvalue",
                    Some(span),
                ));
            }
            _ => self.emit_inst(|data| Ok(data.dfg_mut().new_value().load(place.ptr)))?,
        };
        let ty = match place.ty {
            Type::Array { element, .. } => Type::Pointer(element),
            ty => ty,
        };
        Ok(TypedValue { ty, value })
    }

    fn const_expr_value(&self, expr: &Expr, context: &'static str) -> Result<i64, IrError> {
        self.analysis
            .attributes(expr)
            .and_then(|value| value.value)
            .ok_or_else(|| {
                IrError::lowering(
                    format!("{context} is not a constant expression"),
                    Some(expr.span),
                )
            })
    }

    fn resolve_decl_type(&self, ty: &Type, span: Span) -> Result<Type, IrError> {
        self.resolve_type(ty, span, false, false)
    }

    fn resolve_param_type(&self, ty: &Type, span: Span) -> Result<Type, IrError> {
        self.resolve_type(ty, span, true, true)
    }

    fn resolve_type(
        &self,
        ty: &Type,
        span: Span,
        allow_outer_unsized_array: bool,
        in_param_context: bool,
    ) -> Result<Type, IrError> {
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
                        } else if in_param_context {
                            Err(IrError::lowering(
                                "invalid omitted array length",
                                Some(span),
                            ))
                        } else {
                            Err(IrError::lowering(
                                "unsized array outside parameter",
                                Some(span),
                            ))
                        }
                    }
                    ArrayLength::Expr(expr) => {
                        let len = self.const_expr_value(expr, "array length")?;
                        let len = u64::try_from(len).map_err(|_| {
                            IrError::lowering("invalid array length", Some(expr.span))
                        })?;
                        Ok(Type::Array {
                            element,
                            length: ArrayLength::Const(len),
                        })
                    }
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

    fn lower_type(&self, ty: &Type) -> Result<IrType, IrError> {
        Ok(match ty {
            Type::BType { kind, .. } => match kind {
                BTypeKind::Int | BTypeKind::Bool => IrType::get_i32(),
                BTypeKind::Void => IrType::get_unit(),
            },
            Type::Pointer(pointee) => IrType::get_pointer(self.lower_type(pointee)?),
            Type::Array { element, length } => {
                let ArrayLength::Const(length) = length else {
                    return Err(IrError::lowering(
                        format!("array type `{ty}` is not fully resolved"),
                        None,
                    ));
                };
                IrType::get_array(self.lower_type(element)?, *length as usize)
            }
            Type::Function(function) => IrType::get_function(
                function
                    .params
                    .iter()
                    .map(|param| self.lower_type(param))
                    .collect::<Result<Vec<_>, _>>()?,
                self.lower_type(&function.return_type)?,
            ),
        })
    }

    fn with_current_func<R>(&mut self, f: impl FnOnce(&mut koopa::ir::FunctionData) -> R) -> R {
        let func = self.current_function.expect("current function must exist");
        f(self.program.func_mut(func))
    }

    fn emit_inst(
        &mut self,
        build: impl FnOnce(&mut koopa::ir::FunctionData) -> Result<Value, IrError>,
    ) -> Result<Value, IrError> {
        let value = self.with_current_func(build)?;
        let bb = self
            .current_bb
            .expect("current basic block must exist before emitting instructions");
        self.with_current_func(|data| {
            data.layout_mut()
                .bb_mut(bb)
                .insts_mut()
                .push_key_back(value)
                .expect("instruction must be inserted into the current basic block");
        });
        Ok(value)
    }

    fn emit_terminator(
        &mut self,
        build: impl FnOnce(&mut koopa::ir::FunctionData) -> Value,
    ) -> Result<(), IrError> {
        self.emit_inst(|data| Ok(build(data)))?;
        self.current_bb = None;
        Ok(())
    }

    fn int_const(&mut self, value: i32) -> Result<Value, IrError> {
        Ok(self.with_current_func(|data| data.dfg_mut().new_value().integer(value)))
    }

    fn new_bb(&mut self, name: &str) -> Result<BasicBlock, IrError> {
        self.new_bb_with_name(format!("%{name}"))
    }

    fn new_named_bb(&mut self, base: &str) -> Result<BasicBlock, IrError> {
        let id = self.next_bb_id;
        self.next_bb_id += 1;
        self.new_bb_with_name(format!("%{base}.{id}"))
    }

    fn new_bb_with_name(&mut self, name: String) -> Result<BasicBlock, IrError> {
        Ok(self.with_current_func(|data| data.dfg_mut().new_bb().basic_block(Some(name))))
    }

    fn append_bb(&mut self, bb: BasicBlock) {
        self.with_current_func(|data| {
            data.layout_mut()
                .bbs_mut()
                .push_key_back(bb)
                .expect("basic block must be inserted into the current function layout");
        });
    }

    fn enter_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn leave_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind_local(&mut self, name: String, binding: SymbolBinding) {
        self.scopes
            .last_mut()
            .expect("scope stack must not be empty")
            .insert(name, binding);
    }

    fn lookup(&self, name: &str) -> Option<&SymbolBinding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .or_else(|| self.globals.get(name))
    }
}

fn map_binary_op(op: AstBinaryOp) -> koopa::ir::BinaryOp {
    match op {
        AstBinaryOp::Mul => koopa::ir::BinaryOp::Mul,
        AstBinaryOp::Div => koopa::ir::BinaryOp::Div,
        AstBinaryOp::Rem => koopa::ir::BinaryOp::Mod,
        AstBinaryOp::Add => koopa::ir::BinaryOp::Add,
        AstBinaryOp::Sub => koopa::ir::BinaryOp::Sub,
        AstBinaryOp::Less => koopa::ir::BinaryOp::Lt,
        AstBinaryOp::LessEq => koopa::ir::BinaryOp::Le,
        AstBinaryOp::Greater => koopa::ir::BinaryOp::Gt,
        AstBinaryOp::GreaterEq => koopa::ir::BinaryOp::Ge,
        AstBinaryOp::Equal => koopa::ir::BinaryOp::Eq,
        AstBinaryOp::NotEqual => koopa::ir::BinaryOp::NotEq,
        _ => unreachable!(),
    }
}

fn parse_i32(value: &str, span: Span) -> Result<i32, IrError> {
    value
        .parse::<i32>()
        .map_err(|_| IrError::lowering("invalid integer literal", Some(span)))
}

fn to_i32(value: i64, span: Span) -> Result<i32, IrError> {
    i32::try_from(value).map_err(|_| IrError::lowering("integer constant out of range", Some(span)))
}
