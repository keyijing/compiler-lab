use std::collections::{HashMap, HashSet};

use crate::backend::asm::Reg;
use crate::backend::error::BackendError;
use crate::backend::regalloc::{FunctionAllocation, RegLocation};
use crate::ir::{Address, Function, Inst, LoadSource, Object, VirtualReg};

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
    pub saved_reg_slots: HashMap<Reg, StackSlot>,
}

pub fn layout_frame(
    function: &Function,
    allocation: &FunctionAllocation,
) -> Result<FrameInfo, BackendError> {
    let mut frame = FrameInfo::default();
    let mut offset = 0usize;
    let mut max_call_args = 0usize;
    let mut has_call = false;

    for block in &function.blocks {
        for inst in &block.insts {
            if let Inst::Call { args, .. } = inst {
                has_call = true;
                max_call_args = max_call_args.max(args.len());
            }
        }
    }

    let outgoing_arg_area = max_call_args.saturating_sub(8) * 4;
    frame.outgoing_arg_area = i32::try_from(outgoing_arg_area)
        .map_err(|_| BackendError::lowering("stack argument area is too large"))?;
    offset += outgoing_arg_area;

    let used_objects = collect_used_objects(function);
    for object in function
        .objects
        .iter()
        .filter(|object| used_objects.contains(*object))
    {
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

    let mut spilled = allocation
        .locations
        .iter()
        .filter_map(|(reg, location)| match location {
            RegLocation::Spill => Some(*reg),
            RegLocation::Phys(_) => None,
        })
        .collect::<Vec<_>>();
    spilled.sort_by_key(|reg| reg.index());
    for reg in spilled {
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

    for reg in &allocation.used_callee_saved {
        offset = align_up(offset, 4);
        frame.saved_reg_slots.insert(
            *reg,
            StackSlot {
                offset: i32::try_from(offset)
                    .map_err(|_| BackendError::lowering("saved-register slot is too large"))?,
            },
        );
        offset += 4;
    }

    frame.size = i32::try_from(align_up(offset, 16))
        .map_err(|_| BackendError::lowering("stack frame is too large"))?;
    Ok(frame)
}

fn collect_used_objects(function: &Function) -> HashSet<Object> {
    let mut objects = HashSet::new();
    for block in &function.blocks {
        for inst in &block.insts {
            match inst {
                Inst::Load {
                    src: LoadSource::Address(Address::Object(object)),
                    ..
                }
                | Inst::AddrOf { src: object, .. }
                | Inst::Store {
                    dst: Address::Object(object),
                    ..
                }
                | Inst::Zero {
                    dst: Address::Object(object),
                    ..
                } => {
                    objects.insert(object.clone());
                }
                Inst::Load { .. }
                | Inst::Move { .. }
                | Inst::Store { .. }
                | Inst::Zero { .. }
                | Inst::Phi { .. }
                | Inst::Binary { .. }
                | Inst::Call { .. } => {}
            }
        }
    }
    objects
}

fn align_up(value: usize, align: usize) -> usize {
    let remainder = value % align;
    if remainder == 0 {
        value
    } else {
        value + (align - remainder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ir::{Block, Operand};

    #[test]
    fn layout_frame_skips_objects_not_referenced_by_insts() {
        let unused = Object {
            id: 0,
            name: "unused".to_string(),
            size: 1024,
        };
        let used = Object {
            id: 1,
            name: "used".to_string(),
            size: 4,
        };
        let function = Function {
            label: "main".to_string(),
            params: Vec::new(),
            objects: vec![unused.clone(), used.clone()],
            blocks: vec![Block {
                label: ".Lmain_entry".to_string(),
                insts: vec![Inst::Store {
                    dst: Address::Object(used.clone()),
                    src: Operand::Imm(1),
                }],
                terminator: None,
            }],
        };

        let frame = layout_frame(&function, &FunctionAllocation::default()).unwrap();

        assert!(!frame.object_slots.contains_key(&unused));
        assert_eq!(frame.object_slots.get(&used).unwrap().offset, 0);
        assert_eq!(frame.size, 16);
    }
}
