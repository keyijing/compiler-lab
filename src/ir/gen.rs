use std::collections::HashMap;

use koopa::back::KoopaGenerator;
use koopa::ir::builder_traits::{
    BasicBlockBuilder, GlobalInstBuilder, LocalInstBuilder, ValueBuilder,
};
use koopa::ir::{BasicBlock, Function, Program, Type as IrType, Value};

use crate::frontend::ast::{
    BTypeKind, BinaryOp as AstBinaryOp, CompUnit as SyntaxCompUnit, UnaryOp,
};
use crate::frontend::token::Span;
use crate::ir::error::IrError;
use crate::sema::{
    ArrayLength, Block, BlockItem, CompUnit as SemaCompUnit, CompUnitItem, Decl, Expr, ExprKind,
    FuncDef, Stmt, StmtKind, Type, analyze_comp_unit, normalize_comp_unit,
};

pub fn generate_program_from_comp_unit(unit: &SyntaxCompUnit) -> Result<Program, IrError> {
    analyze_comp_unit(unit)?;
    let ast = normalize_comp_unit(unit);
    generate_program(&ast)
}

pub fn generate_koopa_text_from_comp_unit(unit: &SyntaxCompUnit) -> Result<String, IrError> {
    let program = generate_program_from_comp_unit(unit)?;
    generate_koopa_text(&program)
}

pub fn generate_program(root: &SemaCompUnit) -> Result<Program, IrError> {
    IrGenerator::new().generate(root)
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

struct ExprValue {
    ty: Type,
    value: Option<Value>,
    place: Option<Value>,
    function: Option<Function>,
}

impl ExprValue {
    fn from_value(ty: Type, value: Value) -> Self {
        Self {
            ty,
            value: Some(value),
            place: None,
            function: None,
        }
    }

    fn from_place(ty: Type, place: Value) -> Self {
        Self {
            ty,
            value: None,
            place: Some(place),
            function: None,
        }
    }

    fn from_function(ty: Type, function: Function) -> Self {
        Self {
            ty,
            value: None,
            place: None,
            function: Some(function),
        }
    }
}

struct IrGenerator {
    program: Program,
    globals: HashMap<String, SymbolBinding>,
    global_const_values: HashMap<String, i64>,
    scopes: Vec<HashMap<String, SymbolBinding>>,
    current_function: Option<Function>,
    current_return_type: Option<Type>,
    current_bb: Option<BasicBlock>,
    loop_stack: Vec<LoopContext>,
    next_bb_id: usize,
}

impl IrGenerator {
    fn new() -> Self {
        Self {
            program: Program::new(),
            globals: HashMap::new(),
            global_const_values: HashMap::new(),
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
            let value = self.eval_const_expr(init, &self.global_const_values)?;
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
        if ty.is_scalar() && ty.is_const() {
            if let Some(init) = decl.init.as_ref() {
                let value = self.eval_const_expr(init, &self.global_const_values)?;
                self.global_const_values
                    .insert(decl.var.name.clone(), value);
            }
        }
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
            StmtKind::Expr(expr) => self.lower_expr(expr).map(|_| ()),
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
            let init = self.lower_expr(init_expr)?;
            let init = self.materialize_rvalue(init, init_expr.span)?;
            self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(init, slot)))?;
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
        let expr = self.lower_expr(expr)?;
        let value = self.materialize_rvalue(expr, span)?;
        if ret_ty.is_void() {
            return Err(IrError::lowering(
                "void function cannot return a value",
                Some(span),
            ));
        }
        self.emit_terminator(|data| data.dfg_mut().new_value().ret(Some(value)))?;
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
                let cond = self.lower_expr(expr)?;
                let cond = self.materialize_rvalue(cond, expr.span)?;
                self.emit_terminator(|data| {
                    data.dfg_mut().new_value().branch(cond, true_bb, false_bb)
                })
            }
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<ExprValue, IrError> {
        match &expr.kind {
            ExprKind::Identifier(name) => self.lower_identifier(name, expr.span),
            ExprKind::IntLiteral(value) => Ok(ExprValue::from_value(
                Type::int(),
                self.int_const(parse_i32(value, expr.span)?)?,
            )),
            ExprKind::BoolLiteral(value) => Ok(ExprValue::from_value(
                Type::bool(),
                self.int_const(i32::from(*value))?,
            )),
            ExprKind::Unary(unary) => self.lower_unary(unary.op, &unary.operand, expr.span),
            ExprKind::Binary(binary) => {
                self.lower_binary(binary.op, &binary.lhs, &binary.rhs, expr.span)
            }
            ExprKind::Call(call) => self.lower_call(&call.callee, &call.args, expr.span),
            ExprKind::Index(index) => self.lower_index(&index.base, &index.index, expr.span),
        }
    }

    fn lower_identifier(&self, name: &str, span: Span) -> Result<ExprValue, IrError> {
        let Some(symbol) = self.lookup(name) else {
            return Err(IrError::lowering(
                format!("unknown symbol `{name}`"),
                Some(span),
            ));
        };
        Ok(match symbol.binding {
            Binding::Function { func } => ExprValue::from_function(symbol.ty.clone(), func),
            Binding::Place { ptr } => ExprValue::from_place(symbol.ty.clone(), ptr),
        })
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: &Expr,
        span: Span,
    ) -> Result<ExprValue, IrError> {
        let operand = self.lower_expr(operand)?;
        if op == UnaryOp::Deref {
            let ty = match operand.ty.clone() {
                Type::Pointer(pointee) => *pointee,
                ty => {
                    return Err(IrError::lowering(
                        format!("operator `*` cannot be applied to `{ty}`"),
                        Some(span),
                    ));
                }
            };
            let ptr = self.materialize_rvalue(operand, span)?;
            return Ok(ExprValue::from_place(ty, ptr));
        }

        let value = self.materialize_rvalue(operand, span)?;
        let result = match op {
            UnaryOp::Positive => value,
            UnaryOp::Negative => {
                let zero = self.int_const(0)?;
                self.emit_inst(|data| {
                    Ok(data
                        .dfg_mut()
                        .new_value()
                        .binary(koopa::ir::BinaryOp::Sub, zero, value))
                })?
            }
            UnaryOp::Not => {
                let zero = self.int_const(0)?;
                self.emit_inst(|data| {
                    Ok(data
                        .dfg_mut()
                        .new_value()
                        .binary(koopa::ir::BinaryOp::Eq, value, zero))
                })?
            }
            UnaryOp::Deref => unreachable!("dereference is handled before rvalue materialization"),
        };
        Ok(ExprValue::from_value(
            match op {
                UnaryOp::Not => Type::bool(),
                UnaryOp::Deref => unreachable!("dereference is handled before result typing"),
                _ => Type::int(),
            },
            result,
        ))
    }

    fn lower_binary(
        &mut self,
        op: AstBinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
    ) -> Result<ExprValue, IrError> {
        match op {
            AstBinaryOp::Comma => {
                let _ = self.lower_expr(lhs)?;
                self.lower_expr(rhs)
            }
            AstBinaryOp::Assign => {
                let lhs = self.lower_expr(lhs)?;
                let ptr = lhs.place.ok_or_else(|| {
                    IrError::lowering("assignment target is not an lvalue", Some(span))
                })?;
                let rhs = self.lower_expr(rhs)?;
                let rhs_value = self.materialize_rvalue(rhs, span)?;
                self.emit_inst(|data| Ok(data.dfg_mut().new_value().store(rhs_value, ptr)))?;
                Ok(ExprValue::from_place(lhs.ty, ptr))
            }
            AstBinaryOp::LogicalAnd | AstBinaryOp::LogicalOr => {
                self.lower_logical_expr(op, lhs, rhs)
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
                let lhs = self.lower_expr(lhs)?;
                let lhs = self.materialize_rvalue(lhs, span)?;
                let rhs = self.lower_expr(rhs)?;
                let rhs = self.materialize_rvalue(rhs, span)?;
                let value = self.emit_inst(|data| {
                    Ok(data
                        .dfg_mut()
                        .new_value()
                        .binary(map_binary_op(op), lhs, rhs))
                })?;
                Ok(ExprValue::from_value(
                    match op {
                        AstBinaryOp::Less
                        | AstBinaryOp::LessEq
                        | AstBinaryOp::Greater
                        | AstBinaryOp::GreaterEq
                        | AstBinaryOp::Equal
                        | AstBinaryOp::NotEqual => Type::bool(),
                        _ => Type::int(),
                    },
                    value,
                ))
            }
        }
    }

    fn lower_logical_expr(
        &mut self,
        op: AstBinaryOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<ExprValue, IrError> {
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
        Ok(ExprValue::from_value(Type::bool(), value))
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
    ) -> Result<ExprValue, IrError> {
        let callee = self.lower_expr(callee)?;
        let Some(function) = callee.function else {
            return Err(IrError::lowering(
                "call target is not a function",
                Some(span),
            ));
        };
        let Type::Function(signature) = callee.ty else {
            return Err(IrError::lowering(
                "call target has invalid type",
                Some(span),
            ));
        };
        let mut lowered_args = Vec::with_capacity(args.len());
        for arg in args {
            let span = arg.span;
            let arg = self.lower_expr(arg)?;
            lowered_args.push(self.materialize_rvalue(arg, span)?);
        }
        let value =
            self.emit_inst(|data| Ok(data.dfg_mut().new_value().call(function, lowered_args)))?;
        Ok(ExprValue::from_value(*signature.return_type, value))
    }

    fn lower_index(&mut self, base: &Expr, index: &Expr, span: Span) -> Result<ExprValue, IrError> {
        let base = self.lower_expr(base)?;
        let index_span = index.span;
        let index = self.lower_expr(index)?;
        let index = self.materialize_rvalue(index, index_span)?;
        match base.ty.clone() {
            Type::Array { element, .. } => {
                let ptr = base.place.ok_or_else(|| {
                    IrError::lowering("array indexing requires an addressable base", Some(span))
                })?;
                let value =
                    self.emit_inst(|data| Ok(data.dfg_mut().new_value().get_elem_ptr(ptr, index)))?;
                Ok(ExprValue::from_place(*element, value))
            }
            Type::Pointer(pointee) => {
                let base_value = self.materialize_rvalue(base, span)?;
                let value = self
                    .emit_inst(|data| Ok(data.dfg_mut().new_value().get_ptr(base_value, index)))?;
                Ok(ExprValue::from_place(*pointee, value))
            }
            ty => Err(IrError::lowering(
                format!("cannot index value of type `{ty}`"),
                Some(span),
            )),
        }
    }

    fn materialize_rvalue(&mut self, expr: ExprValue, span: Span) -> Result<Value, IrError> {
        if let Some(value) = expr.value {
            return Ok(value);
        }
        if let Some(ptr) = expr.place {
            return match &expr.ty {
                Type::Array { .. } => {
                    let zero = self.int_const(0)?;
                    Ok(self
                        .emit_inst(|data| Ok(data.dfg_mut().new_value().get_elem_ptr(ptr, zero)))?)
                }
                Type::Function(_) => Err(IrError::lowering(
                    "function value cannot be materialized as rvalue",
                    Some(span),
                )),
                _ => Ok(self.emit_inst(|data| Ok(data.dfg_mut().new_value().load(ptr)))?),
            };
        }
        Err(IrError::lowering(
            "expression has no runtime value",
            Some(span),
        ))
    }

    fn eval_const_expr(&self, expr: &Expr, consts: &HashMap<String, i64>) -> Result<i64, IrError> {
        match &expr.kind {
            ExprKind::Identifier(name) => consts.get(name).copied().ok_or_else(|| {
                IrError::lowering(
                    format!("global initializer for `{name}` is not a constant expression"),
                    Some(expr.span),
                )
            }),
            ExprKind::IntLiteral(value) => value
                .parse::<i64>()
                .map_err(|_| IrError::lowering("invalid integer literal", Some(expr.span))),
            ExprKind::BoolLiteral(value) => Ok(i64::from(*value)),
            ExprKind::Unary(unary) => {
                let value = self.eval_const_expr(&unary.operand, consts)?;
                match unary.op {
                    UnaryOp::Positive => Ok(value),
                    UnaryOp::Negative => value.checked_neg().ok_or_else(|| {
                        IrError::lowering("constant expression overflow", Some(expr.span))
                    }),
                    UnaryOp::Not => Ok(i64::from(value == 0)),
                    UnaryOp::Deref => Err(IrError::lowering(
                        "dereference is not a constant expression",
                        Some(expr.span),
                    )),
                }
            }
            ExprKind::Binary(binary) => {
                let lhs = self.eval_const_expr(&binary.lhs, consts)?;
                let rhs = self.eval_const_expr(&binary.rhs, consts)?;
                let value = match binary.op {
                    AstBinaryOp::Comma => Some(rhs),
                    AstBinaryOp::Mul => lhs.checked_mul(rhs),
                    AstBinaryOp::Div => lhs.checked_div(rhs),
                    AstBinaryOp::Rem => lhs.checked_rem(rhs),
                    AstBinaryOp::Add => lhs.checked_add(rhs),
                    AstBinaryOp::Sub => lhs.checked_sub(rhs),
                    AstBinaryOp::Less => Some(i64::from(lhs < rhs)),
                    AstBinaryOp::LessEq => Some(i64::from(lhs <= rhs)),
                    AstBinaryOp::Greater => Some(i64::from(lhs > rhs)),
                    AstBinaryOp::GreaterEq => Some(i64::from(lhs >= rhs)),
                    AstBinaryOp::Equal => Some(i64::from(lhs == rhs)),
                    AstBinaryOp::NotEqual => Some(i64::from(lhs != rhs)),
                    AstBinaryOp::LogicalAnd => Some(i64::from(lhs != 0 && rhs != 0)),
                    AstBinaryOp::LogicalOr => Some(i64::from(lhs != 0 || rhs != 0)),
                    AstBinaryOp::Assign => None,
                };
                value.ok_or_else(|| {
                    IrError::lowering(
                        "global initializer is not a constant expression",
                        Some(expr.span),
                    )
                })
            }
            _ => Err(IrError::lowering(
                "global initializer is not a constant expression",
                Some(expr.span),
            )),
        }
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
                        let len = self.eval_const_expr(expr, &HashMap::new())?;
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
            let _ = data
                .layout_mut()
                .bb_mut(bb)
                .insts_mut()
                .push_key_back(value);
        });
        Ok(value)
    }

    fn emit_terminator(
        &mut self,
        build: impl FnOnce(&mut koopa::ir::FunctionData) -> Value,
    ) -> Result<(), IrError> {
        let inst = self.emit_inst(|data| Ok(build(data)))?;
        let _ = inst;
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
            let _ = data.layout_mut().bbs_mut().push_key_back(bb);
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
