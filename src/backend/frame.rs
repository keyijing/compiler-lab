use std::collections::{HashMap, HashSet};

use crate::backend::error::BackendError;
use crate::backend::lir::{
    Address, LoadSource, LoweredFunction, LoweredInst, Mem, Object, Operand, StoreDest, VirtualReg,
};

#[derive(Clone, Copy, Debug)]
pub struct StackSlot {
    pub offset: i32,
}

#[derive(Debug, Default)]
pub struct FrameInfo {
    pub size: i32,
    pub outgoing_arg_area: i32,
    pub ra_slot: Option<StackSlot>,
    pub object_slots: HashMap<Object, StackSlot>,
    pub reg_slots: HashMap<VirtualReg, StackSlot>,
}

pub fn layout_frame(function: &LoweredFunction) -> Result<FrameInfo, BackendError> {
    let mut frame = FrameInfo::default();
    let mut offset = 0usize;
    let mut max_call_args = 0usize;
    let mut has_call = false;
    let mut all_regs = HashSet::new();

    all_regs.extend(function.params.iter().copied());

    for block in &function.blocks {
        for inst in &block.insts {
            collect_inst_regs(inst, &mut all_regs);
            if let LoweredInst::Call { args, .. } = inst {
                has_call = true;
                max_call_args = max_call_args.max(args.len());
            }
        }
    }

    let outgoing_arg_area = max_call_args.saturating_sub(8) * 4;
    frame.outgoing_arg_area = i32::try_from(outgoing_arg_area)
        .map_err(|_| BackendError::lowering("stack argument area is too large"))?;
    offset += outgoing_arg_area;

    for object in &function.objects {
        offset = align_up(offset, 4);
        frame.object_slots.insert(
            object.clone(),
            StackSlot {
                offset: i32::try_from(offset)
                    .map_err(|_| BackendError::lowering("stack object offset is too large"))?,
            },
        );
        offset += object.size;
    }

    let mut regs = all_regs.into_iter().collect::<Vec<_>>();
    regs.sort_by_key(|reg| reg.index());
    for reg in regs {
        offset = align_up(offset, 4);
        frame.reg_slots.insert(
            reg,
            StackSlot {
                offset: i32::try_from(offset).map_err(|_| {
                    BackendError::lowering("virtual register spill offset is too large")
                })?,
            },
        );
        offset += 4;
    }

    if has_call {
        offset = align_up(offset, 4);
        frame.ra_slot = Some(StackSlot {
            offset: i32::try_from(offset)
                .map_err(|_| BackendError::lowering("return-address slot is too large"))?,
        });
        offset += 4;
    }

    frame.size = i32::try_from(align_up(offset, 16))
        .map_err(|_| BackendError::lowering("stack frame is too large"))?;
    Ok(frame)
}

impl FrameInfo {
    pub fn outgoing_arg_offset(&self, index: usize) -> i32 {
        (index as i32) * 4
    }
}

fn collect_inst_regs(inst: &LoweredInst, regs: &mut HashSet<VirtualReg>) {
    match inst {
        LoweredInst::Load { dst, src } => {
            regs.insert(*dst);
            collect_load_source_regs(src, regs);
        }
        LoweredInst::AddrOf { dst, .. } => {
            regs.insert(*dst);
        }
        LoweredInst::Move { dst, src } => {
            regs.insert(*dst);
            regs.insert(*src);
        }
        LoweredInst::Store { dst, src } => {
            collect_store_dest_regs(dst, regs);
            collect_operand_regs(src, regs);
        }
        LoweredInst::Binary { dst, lhs, rhs, .. } => {
            regs.insert(*dst);
            collect_operand_regs(lhs, regs);
            collect_operand_regs(rhs, regs);
        }
        LoweredInst::Branch { cond, .. } => {
            collect_operand_regs(cond, regs);
        }
        LoweredInst::Jump { .. } => {}
        LoweredInst::Call { dst, args, .. } => {
            if let Some(dst) = dst {
                regs.insert(*dst);
            }
            for arg in args {
                collect_operand_regs(arg, regs);
            }
        }
        LoweredInst::Ret { value } => {
            if let Some(value) = value {
                collect_operand_regs(value, regs);
            }
        }
    }
}

fn collect_load_source_regs(source: &LoadSource, regs: &mut HashSet<VirtualReg>) {
    match source {
        LoadSource::Imm(_) => {}
        LoadSource::Address(address) => collect_address_regs(address, regs),
        LoadSource::Label(_) => {}
    }
}

fn collect_operand_regs(operand: &Operand, regs: &mut HashSet<VirtualReg>) {
    match operand {
        Operand::Reg(reg) => {
            regs.insert(*reg);
        }
        Operand::Imm(_) => {}
    }
}

fn collect_mem_regs(mem: &Mem, regs: &mut HashSet<VirtualReg>) {
    regs.insert(mem.base);
}

fn collect_address_regs(address: &Address, regs: &mut HashSet<VirtualReg>) {
    if let Address::Mem(mem) = address {
        collect_mem_regs(mem, regs);
    }
}

fn collect_store_dest_regs(dst: &StoreDest, regs: &mut HashSet<VirtualReg>) {
    collect_address_regs(dst, regs);
}

fn align_up(value: usize, align: usize) -> usize {
    let remainder = value % align;
    if remainder == 0 {
        value
    } else {
        value + (align - remainder)
    }
}

pub fn size_of_type(ty: &koopa::ir::Type) -> usize {
    match ty.kind() {
        koopa::ir::TypeKind::Int32 => 4,
        koopa::ir::TypeKind::Unit => 0,
        koopa::ir::TypeKind::Pointer(_) | koopa::ir::TypeKind::Function(_, _) => 4,
        koopa::ir::TypeKind::Array(base, len) => size_of_type(base) * len,
    }
}
