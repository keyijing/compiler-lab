use std::fmt::{self, Write};

use crate::ir::{BranchCond, Data, Global, Inst, Program, Section, Terminator};

pub fn generate_ir_text(program: &Program) -> Result<String, fmt::Error> {
    program.to_text()
}

impl Program {
    pub fn to_text(&self) -> Result<String, fmt::Error> {
        let mut out = String::new();
        for global in &self.globals {
            global.write_to(&mut out)?;
            out.push('\n');
        }
        for function in &self.functions {
            writeln!(out, "fun @{}(", function.label)?;
            for (index, param) in function.params.iter().enumerate() {
                writeln!(out, "  param {index}: {param}")?;
            }
            writeln!(out, ") {{")?;
            for object in &function.objects {
                writeln!(out, "  source {}: {} bytes", object, object.size)?;
            }
            for block in &function.blocks {
                writeln!(out, "{}:", block.label)?;
                for inst in &block.insts {
                    writeln!(out, "  {}", FormatInst(inst))?;
                }
                if let Some(terminator) = &block.terminator {
                    writeln!(out, "  {}", FormatTerminator(terminator))?;
                }
            }
            writeln!(out, "}}")?;
            out.push('\n');
        }
        Ok(out)
    }
}

impl Global {
    fn write_to(&self, out: &mut String) -> Result<(), fmt::Error> {
        writeln!(
            out,
            "global @{} {} align {} {{",
            self.label,
            match self.section {
                Section::Data => ".data",
                Section::Bss => ".bss",
            },
            self.align
        )?;
        for data in &self.data {
            match data {
                Data::Word(value) => writeln!(out, "  .word {value}")?,
                Data::Zero(size) => writeln!(out, "  .zero {size}")?,
            }
        }
        writeln!(out, "}}")
    }
}

struct FormatInst<'a>(&'a Inst);

impl fmt::Display for FormatInst<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Inst::Phi { dst, incoming } => {
                write!(f, "{dst} = phi ")?;
                let mut incoming = incoming.iter().collect::<Vec<_>>();
                incoming.sort_by(|(lhs_pred, _), (rhs_pred, _)| lhs_pred.cmp(rhs_pred));
                for (index, (pred, value)) in incoming.into_iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "[{value}, {pred}]")?;
                }
                Ok(())
            }
            Inst::Move { dst, src } => write!(f, "{dst} = move {src}"),
            Inst::Load { dst, src } => write!(f, "{dst} = load {src}"),
            Inst::AddrOf { dst, src } => write!(f, "{dst} = addr {src}"),
            Inst::Store { dst, src } => write!(f, "store {src}, {dst}"),
            Inst::Zero { dst, size } => write!(f, "zero {size}, {dst}"),
            Inst::Binary { op, dst, lhs, rhs } => write!(f, "{dst} = {op} {lhs}, {rhs}"),
            Inst::Call { dst, callee, args } => {
                if let Some(dst) = dst {
                    write!(f, "{dst} = ")?;
                }
                write!(f, "call @{callee}(")?;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                f.write_str(")")
            }
        }
    }
}

struct FormatTerminator<'a>(&'a Terminator);

impl fmt::Display for FormatTerminator<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => match cond {
                BranchCond::Truthy(cond) => write!(f, "br {cond}, {then_bb}, {else_bb}"),
                BranchCond::Compare { op, lhs, rhs } => {
                    write!(f, "br.{op} {lhs}, {rhs}, {then_bb}, {else_bb}")
                }
            },
            Terminator::Jump { target } => write!(f, "jump {target}"),
            Terminator::Ret { value } => match value {
                Some(value) => write!(f, "ret {value}"),
                None => f.write_str("ret"),
            },
        }
    }
}
