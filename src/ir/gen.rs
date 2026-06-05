use std::collections::HashMap;

use crate::frontend::ast::{BinaryOp as AstBinaryOp, UnaryOp};
use crate::frontend::token::Span;
use crate::ir::error::IrError;
use crate::ir::{
    Address, BinaryOp, Block as IrBlock, BranchCond, CompareOp, Data, Function, Global, Inst,
    LoadSource, Mem, Object, Operand, PhiIncoming, Program, Section, Terminator, VirtualReg,
};
use crate::sema::{
    Analysis, Block, BlockItem, CompUnit as SemaCompUnit, CompUnitItem, Decl, Expr, ExprKind,
    FuncDecl, FuncDef, FunctionType, InitItem, InitVal, Stmt, StmtKind, Type, Var,
};

pub fn generate_program_with_analysis(
    root: &SemaCompUnit,
    analysis: Analysis,
) -> Result<Program, IrError> {
    IrGenerator::new(analysis).generate(root)
}

#[derive(Clone)]
enum Binding {
    Function {
        label: String,
        signature: FunctionType,
    },
    Place {
        place: Place,
    },
}

#[derive(Clone)]
struct SymbolBinding {
    ty: Type,
    binding: Binding,
}

#[derive(Clone)]
enum Place {
    Object(Object),
    Global(String),
    Indirect(VirtualReg),
}

#[derive(Clone)]
struct LoopContext {
    continue_bb: String,
    break_bb: String,
}

#[derive(Clone)]
struct TypedValue {
    ty: Type,
    operand: Operand,
}

#[derive(Clone)]
struct TypedPlace {
    ty: Type,
    place: Place,
}

struct FunctionCallee {
    signature: FunctionType,
    label: String,
}

struct FunctionBuilder {
    label: String,
    params: Vec<VirtualReg>,
    objects: Vec<Object>,
    blocks: Vec<IrBlock>,
}

struct IrGenerator {
    analysis: Analysis,
    program: Program,
    globals: HashMap<String, SymbolBinding>,
    scopes: Vec<HashMap<String, SymbolBinding>>,
    current_function: Option<FunctionBuilder>,
    current_return_type: Option<Type>,
    current_bb: Option<IrBlock>,
    loop_stack: Vec<LoopContext>,
    next_bb_id: usize,
    next_object_id: u32,
    next_vreg: u32,
}

impl IrGenerator {
    fn new(analysis: Analysis) -> Self {
        Self {
            analysis,
            program: Program::default(),
            globals: HashMap::new(),
            scopes: Vec::new(),
            current_function: None,
            current_return_type: None,
            current_bb: None,
            loop_stack: Vec::new(),
            next_bb_id: 0,
            next_object_id: 0,
            next_vreg: 1,
        }
    }

    fn generate(mut self, root: &SemaCompUnit) -> Result<Program, IrError> {
        for item in &root.items {
            match item {
                CompUnitItem::FuncDecl(func) => self.declare_function(func)?,
                CompUnitItem::FuncDef(func) => self.declare_function(&func.decl)?,
                CompUnitItem::Decl(_) => {}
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

    fn declare_function(&mut self, func: &FuncDecl) -> Result<(), IrError> {
        let signature = self.resolved_function_type(func)?;
        if signature.params.len() != func.params.len() {
            return Err(IrError::lowering(
                format!(
                    "function `{}` signature does not match parameters",
                    func.name
                ),
                Some(func.span),
            ));
        }
        self.globals.insert(
            func.name.clone(),
            SymbolBinding {
                ty: Type::Function(signature.clone()),
                binding: Binding::Function {
                    label: func.name.clone(),
                    signature,
                },
            },
        );
        Ok(())
    }

    fn lower_global_decl(&mut self, decl: &Decl) -> Result<(), IrError> {
        let ty = self.resolved_decl_type(decl)?;
        let label = decl.var.name.clone();
        let (section, data) = if let Some(init) = decl.init.as_ref() {
            let mut data = Vec::new();
            self.lower_global_initializer(&ty, init, &mut data)?;
            (Section::Data, data)
        } else {
            (Section::Bss, vec![Data::Zero(type_size(&ty)?)])
        };

        self.program.globals.push(Global {
            section,
            align: 2,
            label: label.clone(),
            data,
        });
        self.globals.insert(
            decl.var.name.clone(),
            SymbolBinding {
                ty,
                binding: Binding::Place {
                    place: Place::Global(label),
                },
            },
        );
        Ok(())
    }

    fn lower_function(&mut self, func: &FuncDef) -> Result<(), IrError> {
        let Some(binding) = self.globals.get(&func.decl.name) else {
            return Err(IrError::lowering(
                format!("unknown function `{}`", func.decl.name),
                Some(func.span()),
            ));
        };
        let Binding::Function {
            label,
            signature: _,
        } = &binding.binding
        else {
            return Err(IrError::lowering(
                format!("`{}` is not a function", func.decl.name),
                Some(func.span()),
            ));
        };

        self.current_function = Some(FunctionBuilder {
            label: label.clone(),
            params: Vec::new(),
            objects: Vec::new(),
            blocks: Vec::new(),
        });
        self.current_return_type = Some(*self.resolved_function_type(&func.decl)?.return_type);
        self.current_bb = None;
        self.loop_stack.clear();
        self.scopes.clear();
        self.scopes.push(self.globals.clone());

        let entry = self.function_block_label("entry");
        self.append_bb(entry);
        self.enter_scope();

        for param in &func.decl.params {
            let ty = self.resolved_var_type(param)?;
            let incoming = self.alloc_vreg();
            self.current_func_mut().params.push(incoming);
            let slot = self.new_source_object(&param.name, type_size(&ty)?);
            self.emit_inst(Inst::Store {
                dst: self.address_from_place(&Place::Object(slot.clone())),
                src: Operand::Reg(incoming),
            })?;
            self.bind_local(
                param.name.clone(),
                SymbolBinding {
                    ty,
                    binding: Binding::Place {
                        place: Place::Object(slot),
                    },
                },
            );
        }

        self.lower_block(&func.body)?;

        if self.current_bb.is_some() {
            if self
                .current_return_type
                .as_ref()
                .expect("return type must exist")
                .is_void()
            {
                self.emit_terminator(Terminator::Ret { value: None })?;
            } else {
                self.emit_terminator(Terminator::Ret {
                    value: Some(Operand::Imm(0)),
                })?;
            }
        }

        self.leave_scope();
        let function = self.current_function.take().expect("function must exist");
        self.program.functions.push(Function {
            label: function.label,
            params: function.params,
            objects: function.objects,
            blocks: function.blocks,
        });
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
            StmtKind::Expr(expr) => {
                self.lower_value(expr)?;
                Ok(())
            }
            StmtKind::Block(block) => self.lower_block(block),
            StmtKind::If(branch) => {
                self.lower_if(&branch.condition, &branch.then_branch, &branch.else_branch)
            }
            StmtKind::While(loop_stmt) => self.lower_while(&loop_stmt.condition, &loop_stmt.body),
            StmtKind::Break => {
                let Some(loop_ctx) = self.loop_stack.last().cloned() else {
                    return Err(IrError::lowering(
                        "`break` used outside loop",
                        Some(stmt.span),
                    ));
                };
                self.emit_terminator(Terminator::Jump {
                    target: loop_ctx.break_bb,
                })?;
                Ok(())
            }
            StmtKind::Continue => {
                let Some(loop_ctx) = self.loop_stack.last().cloned() else {
                    return Err(IrError::lowering(
                        "`continue` used outside loop",
                        Some(stmt.span),
                    ));
                };
                self.emit_terminator(Terminator::Jump {
                    target: loop_ctx.continue_bb,
                })?;
                Ok(())
            }
            StmtKind::Return => self.lower_return(None, stmt.span),
            StmtKind::ReturnValue(expr) => self.lower_return(Some(expr), stmt.span),
        }
    }

    fn lower_local_decl(&mut self, decl: &Decl) -> Result<(), IrError> {
        let ty = self.resolved_decl_type(decl)?;
        let slot = self.new_source_object(&decl.var.name, type_size(&ty)?);

        if let Some(init) = decl.init.as_ref() {
            if matches!(ty, Type::Array { .. }) {
                let base = self.place_addr_reg(&Place::Object(slot.clone()))?;
                self.lower_local_initializer(&ty, init, base, 0)?;
            } else {
                let expr = match init.items.as_slice() {
                    [InitItem::Expr(expr)] => expr,
                    [] => {
                        return Err(IrError::lowering(
                            "empty scalar initializer",
                            Some(init.span),
                        ));
                    }
                    [InitItem::Zero(_)] => {
                        return Err(IrError::lowering(
                            "zero initializer is not a scalar expression",
                            Some(init.span),
                        ));
                    }
                    _ => {
                        return Err(IrError::lowering(
                            "scalar initializer has too many values",
                            Some(init.span),
                        ));
                    }
                };
                let value = self.lower_value(expr)?;
                self.emit_inst(Inst::Store {
                    dst: self.address_from_place(&Place::Object(slot.clone())),
                    src: value.operand,
                })?;
            }
        }

        self.bind_local(
            decl.var.name.clone(),
            SymbolBinding {
                ty,
                binding: Binding::Place {
                    place: Place::Object(slot),
                },
            },
        );
        Ok(())
    }

    fn lower_global_initializer(
        &self,
        ty: &Type,
        init: &InitVal,
        data: &mut Vec<Data>,
    ) -> Result<(), IrError> {
        match ty {
            Type::Function(_) => Err(IrError::lowering(
                "function cannot be initialized",
                Some(init.span),
            )),
            _ => {
                for item in &init.items {
                    match item {
                        InitItem::Expr(expr) => {
                            let value = self.const_expr_value(expr)?.ok_or_else(|| {
                                IrError::lowering(
                                    "global initializer is not a constant expression",
                                    Some(expr.span),
                                )
                            })?;
                            let Operand::Imm(value) = value.operand else {
                                unreachable!("constant expressions lower to immediate operands")
                            };
                            data.push(Data::Word(value));
                        }
                        InitItem::Zero(size) => push_zero_data(data, *size),
                    }
                }
                Ok(())
            }
        }
    }

    fn lower_local_initializer(
        &mut self,
        ty: &Type,
        init: &InitVal,
        base: VirtualReg,
        offset: i32,
    ) -> Result<(), IrError> {
        match ty {
            Type::Function(_) => Err(IrError::lowering(
                "function cannot be initialized",
                Some(init.span),
            )),
            _ => {
                let mut current_offset = offset;
                for item in &init.items {
                    match item {
                        InitItem::Expr(expr) => {
                            let value = self.lower_value(expr)?;
                            self.emit_inst(Inst::Store {
                                dst: Address::Mem(Mem {
                                    base,
                                    offset: current_offset,
                                }),
                                src: value.operand,
                            })?;
                            current_offset = current_offset.checked_add(4).ok_or_else(|| {
                                IrError::lowering("initializer offset overflow", None)
                            })?;
                        }
                        InitItem::Zero(size) => {
                            if *size != 0 {
                                self.emit_inst(Inst::Zero {
                                    dst: Address::Mem(Mem {
                                        base,
                                        offset: current_offset,
                                    }),
                                    size: *size,
                                })?;
                            }
                            current_offset = current_offset
                                .checked_add(i32::try_from(*size).map_err(|_| {
                                    IrError::lowering("initializer offset is too large", None)
                                })?)
                                .ok_or_else(|| {
                                    IrError::lowering("initializer offset overflow", None)
                                })?;
                        }
                    }
                }
                Ok(())
            }
        }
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

        self.lower_condition(condition, then_bb.clone(), else_bb.clone())?;

        self.append_bb(then_bb.clone());
        self.lower_stmt(then_branch)?;
        if self.current_bb.is_some() {
            self.emit_terminator(Terminator::Jump {
                target: end_bb.clone(),
            })?;
        }

        self.append_bb(else_bb.clone());
        self.lower_stmt(else_branch)?;
        if self.current_bb.is_some() {
            self.emit_terminator(Terminator::Jump {
                target: end_bb.clone(),
            })?;
        }

        self.append_bb(end_bb);
        Ok(())
    }

    fn lower_while(&mut self, condition: &Expr, body: &Stmt) -> Result<(), IrError> {
        let cond_bb = self.new_named_bb("while.cond")?;
        let body_bb = self.new_named_bb("while.body")?;
        let end_bb = self.new_named_bb("while.end")?;

        self.emit_terminator(Terminator::Jump {
            target: cond_bb.clone(),
        })?;

        self.append_bb(cond_bb.clone());
        self.lower_condition(condition, body_bb.clone(), end_bb.clone())?;

        self.loop_stack.push(LoopContext {
            continue_bb: cond_bb.clone(),
            break_bb: end_bb.clone(),
        });
        self.append_bb(body_bb.clone());
        self.lower_stmt(body)?;
        if self.current_bb.is_some() {
            self.emit_terminator(Terminator::Jump {
                target: cond_bb.clone(),
            })?;
        }
        self.loop_stack.pop();

        self.append_bb(end_bb);
        Ok(())
    }

    fn lower_return(&mut self, expr: Option<&Expr>, span: Span) -> Result<(), IrError> {
        let ret_ty = self
            .current_return_type
            .as_ref()
            .expect("return type must exist")
            .clone();
        let Some(expr) = expr else {
            self.emit_terminator(Terminator::Ret { value: None })?;
            return Ok(());
        };
        let value = self.lower_value(expr)?;
        if ret_ty.is_void() {
            return Err(IrError::lowering(
                "void function cannot return a value",
                Some(span),
            ));
        }
        self.emit_terminator(Terminator::Ret {
            value: Some(value.operand),
        })?;
        Ok(())
    }

    fn lower_condition(
        &mut self,
        expr: &Expr,
        true_bb: String,
        false_bb: String,
    ) -> Result<(), IrError> {
        match &expr.kind {
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::LogicalAnd => {
                let rhs_bb = self.new_named_bb("land.rhs")?;
                self.lower_condition(&binary.lhs, rhs_bb.clone(), false_bb.clone())?;
                self.append_bb(rhs_bb);
                self.lower_condition(&binary.rhs, true_bb, false_bb)
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::LogicalOr => {
                let rhs_bb = self.new_named_bb("lor.rhs")?;
                self.lower_condition(&binary.lhs, true_bb.clone(), rhs_bb.clone())?;
                self.append_bb(rhs_bb);
                self.lower_condition(&binary.rhs, true_bb, false_bb)
            }
            ExprKind::Binary(binary) if compare_op_from_ast(binary.op).is_some() => {
                let lhs = self.lower_value(&binary.lhs)?;
                let rhs = self.lower_value(&binary.rhs)?;
                self.emit_terminator(Terminator::Branch {
                    cond: BranchCond::Compare {
                        op: compare_op_from_ast(binary.op)
                            .expect("comparison op matched before lowering"),
                        lhs: lhs.operand,
                        rhs: rhs.operand,
                    },
                    then_bb: true_bb,
                    else_bb: false_bb,
                })
            }
            _ => {
                let cond = self.lower_value(expr)?;
                self.emit_terminator(Terminator::Branch {
                    cond: BranchCond::Truthy(cond.operand),
                    then_bb: true_bb,
                    else_bb: false_bb,
                })
            }
        }
    }

    fn lower_value(&mut self, expr: &Expr) -> Result<TypedValue, IrError> {
        let constant = self.const_expr_value(expr)?;

        let lowered = match &expr.kind {
            ExprKind::Identifier(name) => {
                let place = self.lower_identifier_place(name, expr.span)?;
                self.materialize_place(place, expr.span)
            }
            ExprKind::IntLiteral(_) | ExprKind::BoolLiteral(_) => Ok(constant
                .clone()
                .expect("literal constants must have semantic values")),
            ExprKind::Unary(unary) => self.lower_unary_value(unary.op, &unary.operand, expr.span),
            ExprKind::Binary(binary) => {
                self.lower_binary_value(binary.op, &binary.lhs, &binary.rhs, expr.span)
            }
            ExprKind::Call(call) => self.lower_call_value(&call.callee, &call.args, expr.span),
            ExprKind::Index(index) => {
                let place = self.lower_index_place(&index.base, &index.index, expr.span)?;
                self.materialize_place(place, expr.span)
            }
        }?;

        Ok(constant.unwrap_or(lowered))
    }

    fn const_expr_value(&self, expr: &Expr) -> Result<Option<TypedValue>, IrError> {
        let Some(attributes) = self.analysis.expr_attributes(expr) else {
            return Err(IrError::lowering(
                "missing expression attributes",
                Some(expr.span),
            ));
        };
        let Some(value) = attributes.value else {
            return Ok(None);
        };
        Ok(Some(TypedValue {
            ty: attributes.ty.clone(),
            operand: Operand::Imm(to_i32(value, expr.span)?),
        }))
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
                self.lower_value(&binary.lhs)?;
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
        match &symbol.binding {
            Binding::Function { label, .. } => Ok(TypedPlace {
                ty: symbol.ty.clone(),
                place: Place::Global(label.clone()),
            }),
            Binding::Place { place } => Ok(TypedPlace {
                ty: symbol.ty.clone(),
                place: place.clone(),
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
                let Binding::Function { label, signature } = &symbol.binding else {
                    return Err(IrError::lowering(
                        "call target is not a function",
                        Some(span),
                    ));
                };
                Ok(FunctionCallee {
                    signature: signature.clone(),
                    label: label.clone(),
                })
            }
            ExprKind::Binary(binary) if binary.op == AstBinaryOp::Comma => {
                self.lower_value(&binary.lhs)?;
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
        let base = self.operand_as_reg(operand.operand)?;
        Ok(TypedPlace {
            ty,
            place: Place::Indirect(base),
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
        if op == UnaryOp::AddressOf {
            let place = self.lower_place(operand)?;
            let operand = Operand::Reg(self.place_addr_reg(&place.place)?);
            return Ok(TypedValue {
                ty: Type::Pointer(Box::new(place.ty)),
                operand,
            });
        }

        let operand = self.lower_value(operand)?;
        let value = match op {
            UnaryOp::Positive => operand.operand,
            UnaryOp::Negative => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Binary {
                    op: BinaryOp::Sub,
                    dst,
                    lhs: Operand::Imm(0),
                    rhs: operand.operand,
                })?;
                Operand::Reg(dst)
            }
            UnaryOp::Not => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Binary {
                    op: BinaryOp::Eq,
                    dst,
                    lhs: operand.operand,
                    rhs: Operand::Imm(0),
                })?;
                Operand::Reg(dst)
            }
            UnaryOp::Deref => unreachable!("dereference is handled before rvalue materialization"),
            UnaryOp::AddressOf => {
                unreachable!("address-of is handled before rvalue materialization")
            }
        };
        Ok(TypedValue {
            ty: match op {
                UnaryOp::Not => Type::bool(),
                UnaryOp::Deref => unreachable!("dereference is handled before result typing"),
                UnaryOp::AddressOf => unreachable!("address-of is handled before result typing"),
                _ => Type::int(),
            },
            operand: value,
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
                self.lower_value(lhs)?;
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
                let ir_op = map_binary_op(op);
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Binary {
                    op: ir_op,
                    dst,
                    lhs: lhs.operand,
                    rhs: rhs.operand,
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
                    operand: Operand::Reg(dst),
                })
            }
        }
    }

    fn lower_assignment_place(&mut self, lhs: &Expr, rhs: &Expr) -> Result<TypedPlace, IrError> {
        let place = self
            .lower_place(lhs)
            .map_err(|_| IrError::lowering("assignment target is not an lvalue", Some(lhs.span)))?;
        let rhs = self.lower_value(rhs)?;
        self.emit_inst(Inst::Store {
            dst: self.address_from_place(&place.place),
            src: rhs.operand,
        })?;
        Ok(place)
    }

    fn lower_logical_value(
        &mut self,
        op: AstBinaryOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<TypedValue, IrError> {
        let rhs_bb = self.new_named_bb("logic.rhs")?;
        let true_bb = self.new_named_bb("logic.true")?;
        let false_bb = self.new_named_bb("logic.false")?;
        let end_bb = self.new_named_bb("logic.end")?;

        match op {
            AstBinaryOp::LogicalAnd => {
                self.lower_condition(lhs, rhs_bb.clone(), false_bb.clone())?
            }
            AstBinaryOp::LogicalOr => self.lower_condition(lhs, true_bb.clone(), rhs_bb.clone())?,
            _ => unreachable!(),
        }

        self.append_bb(rhs_bb.clone());
        self.lower_condition(rhs, true_bb.clone(), false_bb.clone())?;

        self.append_bb(true_bb.clone());
        self.emit_terminator(Terminator::Jump {
            target: end_bb.clone(),
        })?;

        self.append_bb(false_bb.clone());
        self.emit_terminator(Terminator::Jump {
            target: end_bb.clone(),
        })?;

        self.append_bb(end_bb);
        let result = self.alloc_vreg();
        self.emit_inst(Inst::Phi {
            dst: result,
            incoming: PhiIncoming::from([(true_bb, Operand::Imm(1)), (false_bb, Operand::Imm(0))]),
        })?;
        Ok(TypedValue {
            ty: Type::bool(),
            operand: Operand::Reg(result),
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
            lowered_args.push(self.lower_value(arg)?.operand);
        }
        let ret_ty = *callee.signature.return_type;
        let dst = if ret_ty.is_void() {
            None
        } else {
            Some(self.alloc_vreg())
        };
        self.emit_inst(Inst::Call {
            dst,
            callee: callee.label,
            args: lowered_args,
        })?;
        Ok(TypedValue {
            ty: ret_ty,
            operand: dst.map_or(Operand::Imm(0), Operand::Reg),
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
            .expr_attributes(base)
            .map(|attributes| attributes.ty.clone())
            .ok_or_else(|| IrError::lowering("missing expression type", Some(base.span)))?;
        match base_ty {
            Type::Array { element, .. } => {
                let base = self.lower_place(base)?;
                let base = self.place_addr_reg(&base.place)?;
                let index = self.lower_value(index)?;
                let ptr = self.lower_ptr_offset(base, index.operand, type_size(&element)?)?;
                Ok(TypedPlace {
                    ty: *element,
                    place: Place::Indirect(ptr),
                })
            }
            Type::Pointer(pointee) => {
                let base = self.lower_value(base)?;
                let base = self.operand_as_reg(base.operand)?;
                let index = self.lower_value(index)?;
                let ptr = self.lower_ptr_offset(base, index.operand, type_size(&pointee)?)?;
                Ok(TypedPlace {
                    ty: *pointee,
                    place: Place::Indirect(ptr),
                })
            }
            ty => Err(IrError::lowering(
                format!("cannot index value of type `{ty}`"),
                Some(span),
            )),
        }
    }

    fn materialize_place(&mut self, place: TypedPlace, _span: Span) -> Result<TypedValue, IrError> {
        let operand = match &place.ty {
            Type::Array { .. } | Type::Function(_) => {
                Operand::Reg(self.place_addr_reg(&place.place)?)
            }
            _ => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Load {
                    dst,
                    src: LoadSource::Address(self.address_from_place(&place.place)),
                })?;
                Operand::Reg(dst)
            }
        };
        let ty = match place.ty {
            Type::Array { element, .. } => Type::Pointer(element),
            ty => ty,
        };
        Ok(TypedValue { ty, operand })
    }

    fn lower_ptr_offset(
        &mut self,
        base: VirtualReg,
        index: Operand,
        scale: usize,
    ) -> Result<VirtualReg, IrError> {
        let rhs = if scale == 1 {
            index
        } else {
            let scaled = self.alloc_vreg();
            self.emit_inst(Inst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: index,
                rhs: Operand::Imm(
                    i32::try_from(scale)
                        .map_err(|_| IrError::lowering("pointer scale is too large", None))?,
                ),
            })?;
            Operand::Reg(scaled)
        };
        let dst = self.alloc_vreg();
        self.emit_inst(Inst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(base),
            rhs,
        })?;
        Ok(dst)
    }

    fn operand_as_reg(&mut self, operand: Operand) -> Result<VirtualReg, IrError> {
        match operand {
            Operand::Reg(reg) => Ok(reg),
            Operand::Imm(value) => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Load {
                    dst,
                    src: LoadSource::Imm(value),
                })?;
                Ok(dst)
            }
        }
    }

    fn place_addr_reg(&mut self, place: &Place) -> Result<VirtualReg, IrError> {
        match place {
            Place::Object(object) => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::AddrOf {
                    dst,
                    src: object.clone(),
                })?;
                Ok(dst)
            }
            Place::Global(label) => {
                let dst = self.alloc_vreg();
                self.emit_inst(Inst::Load {
                    dst,
                    src: LoadSource::Label(label.clone()),
                })?;
                Ok(dst)
            }
            Place::Indirect(reg) => Ok(*reg),
        }
    }

    fn address_from_place(&self, place: &Place) -> Address {
        match place {
            Place::Object(object) => Address::Object(object.clone()),
            Place::Global(label) => Address::Global(label.clone()),
            Place::Indirect(base) => Address::Mem(Mem {
                base: *base,
                offset: 0,
            }),
        }
    }

    fn emit_inst(&mut self, inst: Inst) -> Result<(), IrError> {
        self.current_bb
            .as_mut()
            .expect("current basic block must exist before emitting instructions")
            .insts
            .push(inst);
        Ok(())
    }

    fn emit_terminator(&mut self, terminator: Terminator) -> Result<(), IrError> {
        let mut block = self
            .current_bb
            .take()
            .expect("current basic block must exist before emitting terminators");
        if block.terminator.is_some() {
            return Err(IrError::lowering(
                format!("basic block `{}` already has a terminator", block.label),
                None,
            ));
        }
        block.terminator = Some(terminator);
        self.current_func_mut().blocks.push(block);
        Ok(())
    }

    fn new_named_bb(&mut self, base: &str) -> Result<String, IrError> {
        let id = self.next_bb_id;
        self.next_bb_id += 1;
        Ok(self.function_block_label(&format!("{base}.{id}")))
    }

    fn function_block_label(&self, raw: &str) -> String {
        let function = self
            .current_function
            .as_ref()
            .expect("current function must exist");
        format!(".L{}.{}", function.label, raw)
    }

    fn append_bb(&mut self, label: String) {
        if let Some(block) = self.current_bb.take() {
            self.current_func_mut().blocks.push(block);
        }
        self.current_bb = Some(IrBlock {
            label,
            insts: Vec::new(),
            terminator: None,
        });
    }

    fn new_source_object(&mut self, base: &str, size: usize) -> Object {
        let id = self.next_object_id;
        self.next_object_id += 1;
        let object = Object {
            id,
            name: base.to_string(),
            size,
        };
        self.current_func_mut().objects.push(object.clone());
        object
    }

    fn alloc_vreg(&mut self) -> VirtualReg {
        let reg = VirtualReg(self.next_vreg);
        self.next_vreg += 1;
        reg
    }

    fn current_func_mut(&mut self) -> &mut FunctionBuilder {
        self.current_function
            .as_mut()
            .expect("current function must exist")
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

    fn resolved_decl_type(&self, decl: &Decl) -> Result<Type, IrError> {
        self.analysis
            .resolved_decl_type(decl)
            .cloned()
            .ok_or_else(|| {
                IrError::lowering(
                    format!("missing resolved declaration type for `{}`", decl.var.name),
                    Some(decl.var.span),
                )
            })
    }

    fn resolved_var_type(&self, var: &Var) -> Result<Type, IrError> {
        self.analysis
            .resolved_var_type(var)
            .cloned()
            .ok_or_else(|| {
                IrError::lowering(
                    format!("missing resolved variable type for `{}`", var.name),
                    Some(var.span),
                )
            })
    }

    fn resolved_function_type(&self, func: &FuncDecl) -> Result<FunctionType, IrError> {
        self.analysis
            .resolved_function_type(func)
            .cloned()
            .ok_or_else(|| {
                IrError::lowering(
                    format!("missing resolved function type for `{}`", func.name),
                    Some(func.span),
                )
            })
    }
}

fn map_binary_op(op: AstBinaryOp) -> BinaryOp {
    match op {
        AstBinaryOp::Mul => BinaryOp::Mul,
        AstBinaryOp::Div => BinaryOp::Div,
        AstBinaryOp::Rem => BinaryOp::Mod,
        AstBinaryOp::Add => BinaryOp::Add,
        AstBinaryOp::Sub => BinaryOp::Sub,
        AstBinaryOp::Less => BinaryOp::Lt,
        AstBinaryOp::LessEq => BinaryOp::Le,
        AstBinaryOp::Greater => BinaryOp::Gt,
        AstBinaryOp::GreaterEq => BinaryOp::Ge,
        AstBinaryOp::Equal => BinaryOp::Eq,
        AstBinaryOp::NotEqual => BinaryOp::NotEq,
        _ => unreachable!(),
    }
}

fn compare_op_from_ast(op: AstBinaryOp) -> Option<CompareOp> {
    match op {
        AstBinaryOp::Less => Some(CompareOp::Lt),
        AstBinaryOp::LessEq => Some(CompareOp::Le),
        AstBinaryOp::Greater => Some(CompareOp::Gt),
        AstBinaryOp::GreaterEq => Some(CompareOp::Ge),
        AstBinaryOp::Equal => Some(CompareOp::Eq),
        AstBinaryOp::NotEqual => Some(CompareOp::NotEq),
        _ => None,
    }
}

fn type_size(ty: &Type) -> Result<usize, IrError> {
    ty.size()
        .ok_or_else(|| IrError::lowering(format!("array type `{ty}` is not fully resolved"), None))
}

fn push_zero_data(data: &mut Vec<Data>, size: usize) {
    if size == 0 {
        return;
    }
    match data.last_mut() {
        Some(Data::Zero(previous)) => *previous += size,
        _ => data.push(Data::Zero(size)),
    }
}

fn to_i32(value: i64, span: Span) -> Result<i32, IrError> {
    i32::try_from(value).map_err(|_| IrError::lowering("integer constant out of range", Some(span)))
}
