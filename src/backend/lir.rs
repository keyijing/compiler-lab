use std::fmt;

use koopa::ir::BasicBlock;

#[derive(Clone, Debug, Default)]
pub struct LoweredProgram {
    pub globals: Vec<LoweredGlobal>,
    pub functions: Vec<LoweredFunction>,
}

#[derive(Clone, Debug)]
pub struct LoweredGlobal {
    pub section: Section,
    pub align: u8,
    pub label: String,
    pub data: Vec<LoweredData>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Data,
    Bss,
}

#[derive(Clone, Debug)]
pub enum LoweredData {
    Word(i32),
    Zero(usize),
}

#[derive(Clone, Debug)]
pub struct LoweredFunction {
    pub label: String,
    pub params: Vec<VirtualReg>,
    pub objects: Vec<Object>,
    pub blocks: Vec<LoweredBlock>,
}

#[derive(Clone, Debug)]
pub struct LoweredBlock {
    pub label: BasicBlock,
    pub insts: Vec<LoweredInst>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VirtualReg(pub u32);

impl VirtualReg {
    pub const fn index(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Object {
    pub id: u32,
    pub symbol: String,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadSource {
    Address(Address),
    Label(String),
}

pub type StoreDest = Address;

#[derive(Clone, Debug)]
pub enum LoweredInst {
    Load {
        dst: VirtualReg,
        src: LoadSource,
    },
    Move {
        dst: VirtualReg,
        src: VirtualReg,
    },
    Store {
        dst: StoreDest,
        src: Operand,
    },
    Binary {
        op: BinaryOp,
        dst: VirtualReg,
        lhs: Operand,
        rhs: Operand,
    },
    Branch {
        cond: Operand,
        then_bb: BasicBlock,
        else_bb: BasicBlock,
    },
    Jump {
        target: BasicBlock,
    },
    Call {
        dst: Option<VirtualReg>,
        callee: String,
        args: Vec<Operand>,
    },
    Ret {
        value: Option<Operand>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

impl fmt::Display for VirtualReg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "R{}", self.0)
    }
}

impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.symbol, self.id)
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
        }
    }
}

impl fmt::Display for LoadSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => write!(f, "{address}"),
            Self::Label(label) => write!(f, "{label}"),
        }
    }
}
