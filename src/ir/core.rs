use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub globals: Vec<Global>,
    pub functions: Vec<Function>,
}

impl Program {
    pub fn pure_functions(&self) -> HashSet<String> {
        let defined = self
            .functions
            .iter()
            .map(|function| function.label.clone())
            .collect::<HashSet<_>>();
        let mut pure = defined.clone();

        loop {
            let old_len = pure.len();
            let previous_pure = pure.clone();
            pure.retain(|label| {
                let Some(function) = self
                    .functions
                    .iter()
                    .find(|function| function.label == *label)
                else {
                    return false;
                };
                function.blocks.iter().all(|block| {
                    block
                        .insts
                        .iter()
                        .all(|inst| inst.is_pure_for_effects(&defined, &previous_pure))
                })
            });
            if pure.len() == old_len {
                break;
            }
        }

        pure
    }
}

#[derive(Clone, Debug)]
pub struct Global {
    pub section: Section,
    pub align: u8,
    pub label: String,
    pub data: Vec<Data>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Data,
    Bss,
}

#[derive(Clone, Debug)]
pub enum Data {
    Word(i32),
    Zero(usize),
}

#[derive(Clone, Debug)]
pub struct Function {
    pub label: String,
    pub params: Vec<VirtualReg>,
    pub objects: Vec<Object>,
    pub blocks: Vec<Block>,
}

impl Function {
    pub fn block_labels(&self) -> HashMap<&str, usize> {
        self.blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (block.label.as_str(), index))
            .collect()
    }

    pub fn virtual_regs(&self) -> HashSet<VirtualReg> {
        let mut regs = self.params.iter().copied().collect::<HashSet<_>>();
        for block in &self.blocks {
            for inst in &block.insts {
                regs.extend(inst.defs());
                regs.extend(inst.uses());
            }
            if let Some(terminator) = &block.terminator {
                regs.extend(terminator.uses());
            }
        }
        regs
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    pub label: String,
    pub insts: Vec<Inst>,
    pub terminator: Option<Terminator>,
}

impl Block {
    pub fn successor_labels(&self) -> Vec<&str> {
        self.terminator
            .as_ref()
            .map_or_else(Vec::new, Terminator::successor_labels)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VirtualReg(pub u32);

impl VirtualReg {
    pub const fn index(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug)]
pub struct Object {
    pub id: u32,
    pub name: String,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Operand {
    Reg(VirtualReg),
    Imm(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mem {
    pub base: VirtualReg,
    pub offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Mem(Mem),
    Object(Object),
    Global(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadSource {
    Imm(i32),
    Address(Address),
    Label(String),
}

pub type StoreDest = Address;

#[derive(Clone, Debug)]
pub enum Inst {
    Phi {
        dst: VirtualReg,
        incoming: PhiIncoming,
    },
    Move {
        dst: VirtualReg,
        src: VirtualReg,
    },
    Load {
        dst: VirtualReg,
        src: LoadSource,
    },
    AddrOf {
        dst: VirtualReg,
        src: Object,
    },
    Store {
        dst: StoreDest,
        src: Operand,
    },
    Zero {
        dst: Address,
        size: usize,
    },
    Binary {
        op: BinaryOp,
        dst: VirtualReg,
        lhs: Operand,
        rhs: Operand,
    },
    Call {
        dst: Option<VirtualReg>,
        callee: String,
        args: Vec<Operand>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Terminator {
    Branch {
        cond: BranchCond,
        then_bb: String,
        else_bb: String,
    },
    Jump {
        target: String,
    },
    Ret {
        value: Option<Operand>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchCond {
    Truthy(Operand),
    Compare {
        op: CompareOp,
        lhs: Operand,
        rhs: Operand,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompareOp {
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    NotEq,
}

pub type PhiIncoming = HashMap<String, Operand>;

impl Inst {
    pub fn defs(&self) -> Vec<VirtualReg> {
        match self {
            Self::Phi { dst, .. }
            | Self::Move { dst, .. }
            | Self::Load { dst, .. }
            | Self::AddrOf { dst, .. }
            | Self::Binary { dst, .. } => vec![*dst],
            Self::Call { dst, .. } => dst.iter().copied().collect(),
            Self::Store { .. } | Self::Zero { .. } => Vec::new(),
        }
    }

    pub fn uses(&self) -> Vec<VirtualReg> {
        let mut regs = Vec::new();
        match self {
            Self::Phi { incoming, .. } => {
                for value in incoming.values() {
                    collect_operand_regs(value, &mut regs);
                }
            }
            Self::Move { src, .. } => regs.push(*src),
            Self::Load { src, .. } => collect_load_source_regs(src, &mut regs),
            Self::AddrOf { .. } => {}
            Self::Store { dst, src } => {
                collect_address_regs(dst, &mut regs);
                collect_operand_regs(src, &mut regs);
            }
            Self::Zero { dst, .. } => collect_address_regs(dst, &mut regs),
            Self::Binary { lhs, rhs, .. } => {
                collect_operand_regs(lhs, &mut regs);
                collect_operand_regs(rhs, &mut regs);
            }
            Self::Call { args, .. } => {
                for arg in args {
                    collect_operand_regs(arg, &mut regs);
                }
            }
        }
        regs.sort();
        regs.dedup();
        regs
    }

    fn is_pure_for_effects(&self, defined: &HashSet<String>, pure: &HashSet<String>) -> bool {
        match self {
            Self::Store { .. } | Self::Zero { .. } => false,
            Self::Load {
                src: LoadSource::Address(_),
                ..
            } => false,
            Self::Call { callee, .. } => defined.contains(callee) && pure.contains(callee),
            Self::Phi { .. }
            | Self::Move { .. }
            | Self::Load { .. }
            | Self::AddrOf { .. }
            | Self::Binary { .. } => true,
        }
    }
}

impl Terminator {
    pub fn successor_labels(&self) -> Vec<&str> {
        match self {
            Self::Branch {
                then_bb, else_bb, ..
            } => vec![then_bb.as_str(), else_bb.as_str()],
            Self::Jump { target } => vec![target.as_str()],
            Self::Ret { .. } => Vec::new(),
        }
    }

    pub fn replace_successor(&mut self, old: &str, new: &str) {
        match self {
            Self::Branch {
                then_bb, else_bb, ..
            } => {
                if then_bb == old {
                    *then_bb = new.to_string();
                }
                if else_bb == old {
                    *else_bb = new.to_string();
                }
            }
            Self::Jump { target } => {
                if target == old {
                    *target = new.to_string();
                }
            }
            Self::Ret { .. } => {}
        }
    }

    pub fn uses(&self) -> Vec<VirtualReg> {
        let mut regs = Vec::new();
        match self {
            Self::Branch { cond, .. } => cond.collect_regs(&mut regs),
            Self::Jump { .. } => {}
            Self::Ret { value } => {
                if let Some(value) = value {
                    collect_operand_regs(value, &mut regs);
                }
            }
        }
        regs.sort();
        regs.dedup();
        regs
    }
}

impl BranchCond {
    fn collect_regs(&self, regs: &mut Vec<VirtualReg>) {
        match self {
            Self::Truthy(cond) => collect_operand_regs(cond, regs),
            Self::Compare { lhs, rhs, .. } => {
                collect_operand_regs(lhs, regs);
                collect_operand_regs(rhs, regs);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    NotEq,
}

fn collect_load_source_regs(source: &LoadSource, regs: &mut Vec<VirtualReg>) {
    if let LoadSource::Address(address) = source {
        collect_address_regs(address, regs);
    }
}

fn collect_operand_regs(operand: &Operand, regs: &mut Vec<VirtualReg>) {
    if let Operand::Reg(reg) = operand {
        regs.push(*reg);
    }
}

fn collect_address_regs(address: &Address, regs: &mut Vec<VirtualReg>) {
    if let Address::Mem(mem) = address {
        regs.push(mem.base);
    }
}

impl fmt::Display for VirtualReg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "R{}", self.0)
    }
}

impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reg(reg) => write!(f, "{reg}"),
            Self::Imm(value) => write!(f, "{value}"),
        }
    }
}

impl fmt::Display for Mem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.offset, self.base)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mem(mem) => write!(f, "{mem}"),
            Self::Object(object) => write!(f, "{object}"),
            Self::Global(label) => write!(f, "@{label}"),
        }
    }
}

impl fmt::Display for LoadSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Imm(value) => write!(f, "{value}"),
            Self::Address(address) => write!(f, "{address}"),
            Self::Label(label) => write!(f, "&@{label}"),
        }
    }
}

impl fmt::Display for BinaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Mod => "mod",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Shl => "shl",
            Self::Shr => "shr",
            Self::Sar => "sar",
            Self::Lt => "lt",
            Self::Gt => "gt",
            Self::Le => "le",
            Self::Ge => "ge",
            Self::Eq => "eq",
            Self::NotEq => "ne",
        })
    }
}

impl fmt::Display for CompareOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Lt => "lt",
            Self::Gt => "gt",
            Self::Le => "le",
            Self::Ge => "ge",
            Self::Eq => "eq",
            Self::NotEq => "ne",
        })
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Object {}

impl Hash for Object {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}
