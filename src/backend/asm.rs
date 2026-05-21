use std::fmt::{self, Write};

#[derive(Clone, Debug, Default)]
pub struct AsmProgram {
    pub globals: Vec<AsmGlobal>,
    pub functions: Vec<AsmFunction>,
}

impl AsmProgram {
    pub fn to_text(&self) -> Result<String, fmt::Error> {
        let mut out = String::new();
        let mut first = true;

        for global in &self.globals {
            if !first {
                out.push('\n');
            }
            first = false;
            global.write_to(&mut out)?;
        }

        if !self.functions.is_empty() {
            if !first {
                out.push('\n');
            }
            writeln!(out, "  .text")?;
            for (index, function) in self.functions.iter().enumerate() {
                if index != 0 {
                    out.push('\n');
                }
                function.write_to(&mut out)?;
            }
        }

        Ok(out)
    }
}

#[derive(Clone, Debug)]
pub struct AsmGlobal {
    pub section: Section,
    pub align: u8,
    pub label: String,
    pub data: Vec<AsmData>,
}

impl AsmGlobal {
    fn write_to(&self, out: &mut String) -> Result<(), fmt::Error> {
        writeln!(out, "  {}", self.section.directive())?;
        writeln!(out, "  .globl {}", self.label)?;
        writeln!(out, "  .align {}", self.align)?;
        writeln!(out, "{}:", self.label)?;
        for item in &self.data {
            match item {
                AsmData::Word(value) => writeln!(out, "  .word {value}")?,
                AsmData::Zero(size) => writeln!(out, "  .zero {size}")?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Data,
    Bss,
}

impl Section {
    fn directive(self) -> &'static str {
        match self {
            Self::Data => ".data",
            Self::Bss => ".bss",
        }
    }
}

#[derive(Clone, Debug)]
pub enum AsmData {
    Word(i32),
    Zero(usize),
}

#[derive(Clone, Debug)]
pub struct AsmFunction {
    pub label: String,
    pub prologue: Vec<AsmInst>,
    pub body: Vec<AsmInst>,
}

impl AsmFunction {
    fn write_to(&self, out: &mut String) -> Result<(), fmt::Error> {
        writeln!(out, "  .globl {}", self.label)?;
        writeln!(out, "{}:", self.label)?;
        for inst in &self.prologue {
            writeln!(out, "  {inst}")?;
        }
        for inst in &self.body {
            match inst {
                AsmInst::Label(label) => writeln!(out, "{label}:")?,
                _ => writeln!(out, "  {inst}")?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct AsmBlock {
    pub label: String,
    pub insts: Vec<AsmInst>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reg {
    Zero,
    Ra,
    Sp,
    T0,
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
    A0,
    A1,
    A2,
    A3,
    A4,
    A5,
    A6,
    A7,
    S0,
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
    S7,
    S8,
    S9,
    S10,
    S11,
}

impl fmt::Display for Reg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Zero => "zero",
            Self::Ra => "ra",
            Self::Sp => "sp",
            Self::T0 => "t0",
            Self::T1 => "t1",
            Self::T2 => "t2",
            Self::T3 => "t3",
            Self::T4 => "t4",
            Self::T5 => "t5",
            Self::T6 => "t6",
            Self::A0 => "a0",
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
            Self::A4 => "a4",
            Self::A5 => "a5",
            Self::A6 => "a6",
            Self::A7 => "a7",
            Self::S0 => "s0",
            Self::S1 => "s1",
            Self::S2 => "s2",
            Self::S3 => "s3",
            Self::S4 => "s4",
            Self::S5 => "s5",
            Self::S6 => "s6",
            Self::S7 => "s7",
            Self::S8 => "s8",
            Self::S9 => "s9",
            Self::S10 => "s10",
            Self::S11 => "s11",
        })
    }
}

#[derive(Clone, Debug)]
pub enum AsmInst {
    Li { rd: Reg, imm: i32 },
    La { rd: Reg, label: String },
    Mv { rd: Reg, rs: Reg },
    Addi { rd: Reg, rs: Reg, imm: i32 },
    Andi { rd: Reg, rs: Reg, imm: i32 },
    Ori { rd: Reg, rs: Reg, imm: i32 },
    Xori { rd: Reg, rs: Reg, imm: i32 },
    Add { rd: Reg, rs1: Reg, rs2: Reg },
    Sub { rd: Reg, rs1: Reg, rs2: Reg },
    Mul { rd: Reg, rs1: Reg, rs2: Reg },
    Mulh { rd: Reg, rs1: Reg, rs2: Reg },
    Div { rd: Reg, rs1: Reg, rs2: Reg },
    Rem { rd: Reg, rs1: Reg, rs2: Reg },
    And { rd: Reg, rs1: Reg, rs2: Reg },
    Or { rd: Reg, rs1: Reg, rs2: Reg },
    Xor { rd: Reg, rs1: Reg, rs2: Reg },
    Sll { rd: Reg, rs1: Reg, rs2: Reg },
    Srl { rd: Reg, rs1: Reg, rs2: Reg },
    Sra { rd: Reg, rs1: Reg, rs2: Reg },
    Slli { rd: Reg, rs: Reg, imm: i32 },
    Srli { rd: Reg, rs: Reg, imm: i32 },
    Srai { rd: Reg, rs: Reg, imm: i32 },
    Slt { rd: Reg, rs1: Reg, rs2: Reg },
    Seqz { rd: Reg, rs: Reg },
    Snez { rd: Reg, rs: Reg },
    Lw { rd: Reg, offset: i32, base: Reg },
    Sw { rs: Reg, offset: i32, base: Reg },
    Label(String),
    Bnez { rs: Reg, label: String },
    Beqz { rs: Reg, label: String },
    Beq { rs1: Reg, rs2: Reg, label: String },
    Bne { rs1: Reg, rs2: Reg, label: String },
    Blt { rs1: Reg, rs2: Reg, label: String },
    Bge { rs1: Reg, rs2: Reg, label: String },
    J { label: String },
    Jr { rs: Reg },
    Call { label: String },
    Ret,
}

impl fmt::Display for AsmInst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Li { rd, imm } => write!(f, "li {rd}, {imm}"),
            Self::La { rd, label } => write!(f, "la {rd}, {label}"),
            Self::Mv { rd, rs } => write!(f, "mv {rd}, {rs}"),
            Self::Addi { rd, rs, imm } => write!(f, "addi {rd}, {rs}, {imm}"),
            Self::Andi { rd, rs, imm } => write!(f, "andi {rd}, {rs}, {imm}"),
            Self::Ori { rd, rs, imm } => write!(f, "ori {rd}, {rs}, {imm}"),
            Self::Xori { rd, rs, imm } => write!(f, "xori {rd}, {rs}, {imm}"),
            Self::Add { rd, rs1, rs2 } => write!(f, "add {rd}, {rs1}, {rs2}"),
            Self::Sub { rd, rs1, rs2 } => write!(f, "sub {rd}, {rs1}, {rs2}"),
            Self::Mul { rd, rs1, rs2 } => write!(f, "mul {rd}, {rs1}, {rs2}"),
            Self::Mulh { rd, rs1, rs2 } => write!(f, "mulh {rd}, {rs1}, {rs2}"),
            Self::Div { rd, rs1, rs2 } => write!(f, "div {rd}, {rs1}, {rs2}"),
            Self::Rem { rd, rs1, rs2 } => write!(f, "rem {rd}, {rs1}, {rs2}"),
            Self::And { rd, rs1, rs2 } => write!(f, "and {rd}, {rs1}, {rs2}"),
            Self::Or { rd, rs1, rs2 } => write!(f, "or {rd}, {rs1}, {rs2}"),
            Self::Xor { rd, rs1, rs2 } => write!(f, "xor {rd}, {rs1}, {rs2}"),
            Self::Sll { rd, rs1, rs2 } => write!(f, "sll {rd}, {rs1}, {rs2}"),
            Self::Srl { rd, rs1, rs2 } => write!(f, "srl {rd}, {rs1}, {rs2}"),
            Self::Sra { rd, rs1, rs2 } => write!(f, "sra {rd}, {rs1}, {rs2}"),
            Self::Slli { rd, rs, imm } => write!(f, "slli {rd}, {rs}, {imm}"),
            Self::Srli { rd, rs, imm } => write!(f, "srli {rd}, {rs}, {imm}"),
            Self::Srai { rd, rs, imm } => write!(f, "srai {rd}, {rs}, {imm}"),
            Self::Slt { rd, rs1, rs2 } => write!(f, "slt {rd}, {rs1}, {rs2}"),
            Self::Seqz { rd, rs } => write!(f, "seqz {rd}, {rs}"),
            Self::Snez { rd, rs } => write!(f, "snez {rd}, {rs}"),
            Self::Lw { rd, offset, base } => write!(f, "lw {rd}, {offset}({base})"),
            Self::Sw { rs, offset, base } => write!(f, "sw {rs}, {offset}({base})"),
            Self::Label(label) => write!(f, "{label}:"),
            Self::Bnez { rs, label } => write!(f, "bnez {rs}, {label}"),
            Self::Beqz { rs, label } => write!(f, "beqz {rs}, {label}"),
            Self::Beq { rs1, rs2, label } => write!(f, "beq {rs1}, {rs2}, {label}"),
            Self::Bne { rs1, rs2, label } => write!(f, "bne {rs1}, {rs2}, {label}"),
            Self::Blt { rs1, rs2, label } => write!(f, "blt {rs1}, {rs2}, {label}"),
            Self::Bge { rs1, rs2, label } => write!(f, "bge {rs1}, {rs2}, {label}"),
            Self::J { label } => write!(f, "j {label}"),
            Self::Jr { rs } => write!(f, "jr {rs}"),
            Self::Call { label } => write!(f, "call {label}"),
            Self::Ret => f.write_str("ret"),
        }
    }
}
