use std::cell::Ref;
use std::collections::HashMap;
use std::ops::Deref;

use koopa::ir::entities::ValueData;
use koopa::ir::values::BinaryOp as KoopaBinaryOp;
use koopa::ir::{BasicBlock, Function, FunctionData, Program, TypeKind, Value, ValueKind};

use crate::backend::emit::emit_asm_program;
use crate::backend::error::BackendError;
use crate::backend::frame::size_of_type;
use crate::backend::lir::{
    Address, BinaryOp, BlockId, LoadSource, LoweredBlock, LoweredData, LoweredFunction,
    LoweredGlobal, LoweredInst, LoweredProgram, Mem, Object, Operand, Section, StoreDest,
    VirtualReg,
};

pub fn generate_lowered_program(program: &Program) -> Result<LoweredProgram, BackendError> {
    let mut lowerer = ProgramLowerer::new(program);
    lowerer.lower_program()
}

pub fn generate_riscv_program(
    program: &Program,
) -> Result<crate::backend::asm::AsmProgram, BackendError> {
    emit_asm_program(generate_lowered_program(program)?)
}

pub fn generate_riscv_text(program: &Program) -> Result<String, BackendError> {
    generate_riscv_program(program)?
        .to_text()
        .map_err(BackendError::from)
}

struct ProgramLowerer<'a> {
    program: &'a Program,
    global_labels: HashMap<Value, String>,
    next_bb: u32,
}

impl<'a> ProgramLowerer<'a> {
    fn new(program: &'a Program) -> Self {
        Self {
            program,
            global_labels: HashMap::new(),
            next_bb: 1,
        }
    }

    fn lower_program(&mut self) -> Result<LoweredProgram, BackendError> {
        let mut globals = Vec::new();
        for global in self.program.inst_layout() {
            globals.push(self.lower_global(*global)?);
        }

        let mut functions = Vec::new();
        for function in self.program.func_layout() {
            if self.program.func(*function).layout().bbs().is_empty() {
                continue;
            }
            functions.push(self.lower_function(*function)?);
        }

        Ok(LoweredProgram { globals, functions })
    }

    fn lower_global(&mut self, value: Value) -> Result<LoweredGlobal, BackendError> {
        let data = self.program.borrow_value(value);
        let label = self.global_label(value, data.name().as_deref());
        let ValueKind::GlobalAlloc(global) = data.kind() else {
            return Err(BackendError::lowering(format!(
                "unsupported global value kind for `{label}`"
            )));
        };
        let init = self.program.borrow_value(global.init());
        let section = match init.kind() {
            ValueKind::ZeroInit(_) => Section::Bss,
            _ => Section::Data,
        };
        let mut items = Vec::new();
        self.lower_global_init(global.init(), &mut items)?;
        Ok(LoweredGlobal {
            section,
            align: 2,
            label,
            data: items,
        })
    }

    fn lower_global_init(
        &self,
        value: Value,
        out: &mut Vec<LoweredData>,
    ) -> Result<(), BackendError> {
        let data = self.program.borrow_value(value);
        match data.kind() {
            ValueKind::Integer(integer) => {
                out.push(LoweredData::Word(integer.value()));
                Ok(())
            }
            ValueKind::ZeroInit(_) => {
                out.push(LoweredData::Zero(size_of_type(data.ty())));
                Ok(())
            }
            ValueKind::Aggregate(aggregate) => {
                for elem in aggregate.elems() {
                    self.lower_global_init(*elem, out)?;
                }
                Ok(())
            }
            ValueKind::Undef(_) => {
                out.push(LoweredData::Zero(size_of_type(data.ty())));
                Ok(())
            }
            _ => Err(BackendError::lowering(
                "global initializer must be constant data",
            )),
        }
    }

    fn lower_function(&mut self, function: Function) -> Result<LoweredFunction, BackendError> {
        let data = self.program.func(function);
        let mut bb_map = HashMap::new();
        for (bb, _) in data.layout().bbs().iter() {
            bb_map.insert(*bb, self.alloc_bb());
        }

        FunctionLowerer::new(
            self.program,
            data,
            sanitize_symbol(data.name()),
            bb_map,
            self.global_labels.clone(),
        )?
        .lower()
    }

    fn alloc_bb(&mut self) -> BlockId {
        let bb = BlockId::new(self.next_bb);
        self.next_bb += 1;
        bb
    }

    fn global_label(&mut self, value: Value, name: Option<&str>) -> String {
        if let Some(existing) = self.global_labels.get(&value) {
            return existing.clone();
        }
        let fallback = format!("global_{value:?}");
        let label = sanitize_symbol(name.unwrap_or(&fallback));
        self.global_labels.insert(value, label.clone());
        label
    }
}

struct FunctionLowerer<'a> {
    program: &'a Program,
    data: &'a FunctionData,
    function_label: String,
    bb_map: HashMap<BasicBlock, BlockId>,
    global_labels: HashMap<Value, String>,
    next_vreg: u32,
    next_object: u32,
    params: Vec<VirtualReg>,
    objects: Vec<Object>,
    param_regs: HashMap<Value, VirtualReg>,
    value_regs: HashMap<Value, VirtualReg>,
    objects_by_value: HashMap<Value, Object>,
}

impl<'a> FunctionLowerer<'a> {
    fn new(
        program: &'a Program,
        data: &'a FunctionData,
        function_label: String,
        bb_map: HashMap<BasicBlock, BlockId>,
        global_labels: HashMap<Value, String>,
    ) -> Result<Self, BackendError> {
        let mut lowerer = Self {
            program,
            data,
            function_label,
            bb_map,
            global_labels,
            next_vreg: 1,
            next_object: 1,
            params: Vec::new(),
            objects: Vec::new(),
            param_regs: HashMap::new(),
            value_regs: HashMap::new(),
            objects_by_value: HashMap::new(),
        };

        for param in data.params() {
            let reg = lowerer.alloc_vreg();
            lowerer.params.push(reg);
            lowerer.param_regs.insert(*param, reg);
        }

        Ok(lowerer)
    }

    fn lower(mut self) -> Result<LoweredFunction, BackendError> {
        let mut blocks = Vec::new();
        for (block, node) in self.data.layout().bbs().iter() {
            let mut insts = Vec::new();
            for value in node.insts().keys() {
                self.lower_inst(*value, &mut insts)?;
            }
            let label = self
                .bb_map
                .get(block)
                .copied()
                .ok_or_else(|| BackendError::lowering("missing basic-block id"))?;
            blocks.push(LoweredBlock { label, insts });
        }

        Ok(LoweredFunction {
            label: self.function_label,
            params: self.params,
            objects: self.objects,
            blocks,
        })
    }

    fn lower_inst(&mut self, value: Value, out: &mut Vec<LoweredInst>) -> Result<(), BackendError> {
        let data = self.data.dfg().value(value);
        match data.kind() {
            ValueKind::Alloc(_) => {
                let size = match data.ty().kind() {
                    TypeKind::Pointer(base) => size_of_type(base),
                    _ => {
                        return Err(BackendError::lowering(format!(
                            "alloc result `{value:?}` does not have pointer type"
                        )));
                    }
                };
                self.define_object(value, size, data.name().as_deref())?;
                Ok(())
            }
            ValueKind::Load(load) => {
                let dst = self.define_reg(value)?;
                let src = self.value_as_load_source(load.src(), out)?;
                out.push(LoweredInst::Load { dst, src });
                Ok(())
            }
            ValueKind::Store(store) => {
                let dst = self.value_as_store_dest(store.dest(), out)?;
                let src = self.value_as_operand(store.value(), out)?;
                out.push(LoweredInst::Store { dst, src });
                Ok(())
            }
            ValueKind::GetPtr(get_ptr) => self.lower_ptr_offset(
                value,
                get_ptr.src(),
                get_ptr.index(),
                pointee_size(self.value_type(get_ptr.src())?)?,
                out,
            ),
            ValueKind::GetElemPtr(get_elem_ptr) => self.lower_ptr_offset(
                value,
                get_elem_ptr.src(),
                get_elem_ptr.index(),
                element_size(self.value_type(get_elem_ptr.src())?)?,
                out,
            ),
            ValueKind::Binary(binary) => self.lower_binary(
                value,
                map_binary_op(binary.op())?,
                binary.lhs(),
                binary.rhs(),
                out,
            ),
            ValueKind::Branch(branch) => {
                if !branch.true_args().is_empty() || !branch.false_args().is_empty() {
                    return Err(BackendError::lowering(
                        "basic-block arguments are not supported",
                    ));
                }
                let cond = self.value_as_operand(branch.cond(), out)?;
                out.push(LoweredInst::Branch {
                    cond,
                    then_bb: self.bb_of(branch.true_bb())?,
                    else_bb: self.bb_of(branch.false_bb())?,
                });
                Ok(())
            }
            ValueKind::Jump(jump) => {
                if !jump.args().is_empty() {
                    return Err(BackendError::lowering(
                        "basic-block arguments are not supported",
                    ));
                }
                out.push(LoweredInst::Jump {
                    target: self.bb_of(jump.target())?,
                });
                Ok(())
            }
            ValueKind::Call(call) => {
                let dst = if data.ty().is_unit() {
                    None
                } else {
                    Some(self.define_reg(value)?)
                };
                let args = call
                    .args()
                    .iter()
                    .map(|arg| self.value_as_operand(*arg, out))
                    .collect::<Result<Vec<_>, _>>()?;
                out.push(LoweredInst::Call {
                    dst,
                    callee: sanitize_symbol(self.program.func(call.callee()).name()),
                    args,
                });
                Ok(())
            }
            ValueKind::Return(ret) => {
                let value = ret
                    .value()
                    .map(|value| self.value_as_operand(value, out))
                    .transpose()?;
                out.push(LoweredInst::Ret { value });
                Ok(())
            }
            ValueKind::Integer(_)
            | ValueKind::ZeroInit(_)
            | ValueKind::Undef(_)
            | ValueKind::Aggregate(_)
            | ValueKind::FuncArgRef(_)
            | ValueKind::GlobalAlloc(_)
            | ValueKind::BlockArgRef(_) => Err(BackendError::lowering(format!(
                "unsupported local instruction kind for `{value:?}`"
            ))),
        }
    }

    fn lower_ptr_offset(
        &mut self,
        result: Value,
        base: Value,
        index: Value,
        scale: usize,
        out: &mut Vec<LoweredInst>,
    ) -> Result<(), BackendError> {
        let base = self.value_as_reg(base, out)?;
        let index = self.value_as_operand(index, out)?;
        let rhs = if scale == 1 {
            index
        } else {
            let scaled = self.alloc_vreg();
            out.push(LoweredInst::Binary {
                op: BinaryOp::Mul,
                dst: scaled,
                lhs: index,
                rhs: Operand::Imm(
                    i32::try_from(scale)
                        .map_err(|_| BackendError::lowering("pointer scale is too large"))?,
                ),
            });
            Operand::Reg(scaled)
        };
        let dst = self.define_reg(result)?;
        out.push(LoweredInst::Binary {
            op: BinaryOp::Add,
            dst,
            lhs: Operand::Reg(base),
            rhs,
        });
        Ok(())
    }

    fn lower_binary(
        &mut self,
        result: Value,
        op: BinaryOp,
        lhs: Value,
        rhs: Value,
        out: &mut Vec<LoweredInst>,
    ) -> Result<(), BackendError> {
        let dst = self.define_reg(result)?;
        let lhs = self.value_as_operand(lhs, out)?;
        let rhs = self.value_as_operand(rhs, out)?;
        out.push(LoweredInst::Binary { op, dst, lhs, rhs });
        Ok(())
    }

    fn value_as_operand(
        &mut self,
        value: Value,
        out: &mut Vec<LoweredInst>,
    ) -> Result<Operand, BackendError> {
        if value.is_global() {
            let data = self.program.borrow_value(value);
            return match data.kind() {
                ValueKind::Integer(integer) => Ok(Operand::Imm(integer.value())),
                ValueKind::ZeroInit(_) | ValueKind::Undef(_) => Ok(Operand::Imm(0)),
                ValueKind::GlobalAlloc(_) => {
                    Ok(Operand::Reg(self.materialize_load_source(
                        LoadSource::Label(self.global_labels.get(&value).cloned().ok_or_else(
                            || BackendError::lowering("missing global symbol label"),
                        )?),
                        out,
                    )?))
                }
                _ => Err(BackendError::lowering(format!(
                    "unsupported global value use `{value:?}`"
                ))),
            };
        }

        let data = self.data.dfg().value(value);
        match data.kind() {
            ValueKind::Integer(integer) => Ok(Operand::Imm(integer.value())),
            ValueKind::ZeroInit(_) | ValueKind::Undef(_) => Ok(Operand::Imm(0)),
            ValueKind::FuncArgRef(_) => Ok(Operand::Reg(self.param_reg(value)?)),
            ValueKind::Alloc(_) => Ok(Operand::Reg(self.materialize_load_source(
                LoadSource::Address(Address::Object(self.lookup_object(value)?)),
                out,
            )?)),
            ValueKind::Load(_)
            | ValueKind::GetPtr(_)
            | ValueKind::GetElemPtr(_)
            | ValueKind::Binary(_)
            | ValueKind::Call(_) => Ok(Operand::Reg(self.lookup_value_reg(value)?)),
            ValueKind::Aggregate(_) | ValueKind::BlockArgRef(_) | ValueKind::GlobalAlloc(_) => Err(
                BackendError::lowering(format!("unsupported local value use `{value:?}`")),
            ),
            ValueKind::Store(_)
            | ValueKind::Branch(_)
            | ValueKind::Jump(_)
            | ValueKind::Return(_) => Err(BackendError::lowering(format!(
                "unit value `{value:?}` cannot be materialized"
            ))),
        }
    }

    fn value_as_reg(
        &mut self,
        value: Value,
        out: &mut Vec<LoweredInst>,
    ) -> Result<VirtualReg, BackendError> {
        match self.value_as_operand(value, out)? {
            Operand::Reg(reg) => Ok(reg),
            operand => self.materialize_operand(operand, out),
        }
    }

    fn value_as_load_source(
        &mut self,
        value: Value,
        out: &mut Vec<LoweredInst>,
    ) -> Result<LoadSource, BackendError> {
        if value.is_global() {
            let base = self.materialize_load_source(
                LoadSource::Label(
                    self.global_labels
                        .get(&value)
                        .cloned()
                        .ok_or_else(|| BackendError::lowering("missing global symbol label"))?,
                ),
                out,
            )?;
            return Ok(LoadSource::Address(Address::Mem(Mem { base, offset: 0 })));
        }

        match self.data.dfg().value(value).kind() {
            ValueKind::Alloc(_) => {
                let base = self.materialize_load_source(
                    LoadSource::Address(Address::Object(self.lookup_object(value)?)),
                    out,
                )?;
                Ok(LoadSource::Address(Address::Mem(Mem { base, offset: 0 })))
            }
            _ => Ok(LoadSource::Address(Address::Mem(Mem {
                base: self.value_as_reg(value, out)?,
                offset: 0,
            }))),
        }
    }

    fn value_as_store_dest(
        &mut self,
        value: Value,
        out: &mut Vec<LoweredInst>,
    ) -> Result<StoreDest, BackendError> {
        if value.is_global() {
            let base = self.materialize_load_source(
                LoadSource::Label(
                    self.global_labels
                        .get(&value)
                        .cloned()
                        .ok_or_else(|| BackendError::lowering("missing global symbol label"))?,
                ),
                out,
            )?;
            return Ok(Address::Mem(Mem { base, offset: 0 }));
        }

        match self.data.dfg().value(value).kind() {
            ValueKind::Alloc(_) => Ok(Address::Object(self.lookup_object(value)?)),
            _ => Ok(Address::Mem(Mem {
                base: self.value_as_reg(value, out)?,
                offset: 0,
            })),
        }
    }

    fn materialize_operand(
        &mut self,
        operand: Operand,
        out: &mut Vec<LoweredInst>,
    ) -> Result<VirtualReg, BackendError> {
        match operand {
            Operand::Reg(src) => {
                let dst = self.alloc_vreg();
                out.push(LoweredInst::Move { dst, src });
                Ok(dst)
            }
            Operand::Imm(value) => {
                let dst = self.alloc_vreg();
                out.push(LoweredInst::Binary {
                    op: BinaryOp::Add,
                    dst,
                    lhs: Operand::Imm(value),
                    rhs: Operand::Imm(0),
                });
                Ok(dst)
            }
        }
    }

    fn materialize_load_source(
        &mut self,
        src: LoadSource,
        out: &mut Vec<LoweredInst>,
    ) -> Result<VirtualReg, BackendError> {
        let dst = self.alloc_vreg();
        out.push(LoweredInst::Load { dst, src });
        Ok(dst)
    }

    fn define_reg(&mut self, value: Value) -> Result<VirtualReg, BackendError> {
        if let Some(reg) = self.value_regs.get(&value).copied() {
            return Ok(reg);
        }
        let reg = self.alloc_vreg();
        self.value_regs.insert(value, reg);
        Ok(reg)
    }

    fn define_object(
        &mut self,
        value: Value,
        size: usize,
        name: Option<&str>,
    ) -> Result<Object, BackendError> {
        if let Some(object) = self.objects_by_value.get(&value).cloned() {
            return Ok(object);
        }
        let object = self.alloc_object(size, name);
        self.objects.push(object.clone());
        self.objects_by_value.insert(value, object.clone());
        Ok(object)
    }

    fn lookup_value_reg(&self, value: Value) -> Result<VirtualReg, BackendError> {
        self.value_regs.get(&value).copied().ok_or_else(|| {
            BackendError::lowering(format!("value `{value:?}` has no virtual register"))
        })
    }

    fn lookup_object(&self, value: Value) -> Result<Object, BackendError> {
        self.objects_by_value
            .get(&value)
            .cloned()
            .ok_or_else(|| BackendError::lowering(format!("value `{value:?}` has no stack object")))
    }

    fn param_reg(&self, value: Value) -> Result<VirtualReg, BackendError> {
        self.param_regs.get(&value).copied().ok_or_else(|| {
            BackendError::lowering(format!("param `{value:?}` has no virtual register"))
        })
    }

    fn alloc_vreg(&mut self) -> VirtualReg {
        let reg = VirtualReg::new(self.next_vreg);
        self.next_vreg += 1;
        reg
    }

    fn alloc_object(&mut self, size: usize, name: Option<&str>) -> Object {
        let id = self.next_object;
        self.next_object += 1;
        let fallback = format!("obj_{id}");
        Object::new(id, sanitize_symbol(name.unwrap_or(&fallback)), size)
    }

    fn bb_of(&self, bb: BasicBlock) -> Result<BlockId, BackendError> {
        self.bb_map
            .get(&bb)
            .copied()
            .ok_or_else(|| BackendError::lowering("missing basic-block id"))
    }

    fn value_type(&self, value: Value) -> Result<koopa::ir::Type, BackendError> {
        Ok(self.value_data(value)?.ty().clone())
    }

    fn value_data(&self, value: Value) -> Result<ValueDataRef<'_>, BackendError> {
        if value.is_global() {
            Ok(ValueDataRef::Global(self.program.borrow_value(value)))
        } else {
            Ok(ValueDataRef::Local(self.data.dfg().value(value)))
        }
    }
}

enum ValueDataRef<'a> {
    Global(Ref<'a, ValueData>),
    Local(&'a ValueData),
}

impl Deref for ValueDataRef<'_> {
    type Target = ValueData;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Global(data) => data,
            Self::Local(data) => data,
        }
    }
}

fn pointee_size(ty: koopa::ir::Type) -> Result<usize, BackendError> {
    match ty.kind() {
        TypeKind::Pointer(base) => Ok(size_of_type(base)),
        _ => Err(BackendError::lowering("expected pointer type")),
    }
}

fn element_size(ty: koopa::ir::Type) -> Result<usize, BackendError> {
    match ty.kind() {
        TypeKind::Pointer(base) => match base.kind() {
            TypeKind::Array(element, _) => Ok(size_of_type(element)),
            _ => Err(BackendError::lowering(
                "getelemptr source must be a pointer to array",
            )),
        },
        _ => Err(BackendError::lowering(
            "getelemptr source must be a pointer to array",
        )),
    }
}

fn map_binary_op(op: KoopaBinaryOp) -> Result<BinaryOp, BackendError> {
    Ok(match op {
        KoopaBinaryOp::Add => BinaryOp::Add,
        KoopaBinaryOp::Sub => BinaryOp::Sub,
        KoopaBinaryOp::Mul => BinaryOp::Mul,
        KoopaBinaryOp::Div => BinaryOp::Div,
        KoopaBinaryOp::Mod => BinaryOp::Mod,
        KoopaBinaryOp::And => BinaryOp::And,
        KoopaBinaryOp::Or => BinaryOp::Or,
        KoopaBinaryOp::Xor => BinaryOp::Xor,
        KoopaBinaryOp::Shl => BinaryOp::Shl,
        KoopaBinaryOp::Shr => BinaryOp::Shr,
        KoopaBinaryOp::Sar => BinaryOp::Sar,
        KoopaBinaryOp::Lt => BinaryOp::Lt,
        KoopaBinaryOp::Gt => BinaryOp::Gt,
        KoopaBinaryOp::Le => BinaryOp::Le,
        KoopaBinaryOp::Ge => BinaryOp::Ge,
        KoopaBinaryOp::Eq => BinaryOp::Eq,
        KoopaBinaryOp::NotEq => BinaryOp::NotEq,
    })
}

fn sanitize_symbol(raw: &str) -> String {
    let trimmed = raw.trim_start_matches(['@', '%']);
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "_".into() } else { out }
}
