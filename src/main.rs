use std::env;
use std::fs;
use std::path::PathBuf;

use lab::backend::generate_riscv_text;
use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;
use lab::ir::generate_program_with_analysis;
use lab::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

const RUNTIME_DECLS: &str = "\
int getint();
int getch();
int getarray(int *values);
void putint(int value);
void putch(int value);
void putarray(int length, int *values);
void starttime();
void stoptime();
";

fn main() {
    let options = match parse_args(env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            eprintln!("usage: compiler -riscv <input-file> -o <output-file>");
            std::process::exit(2);
        }
    };

    let source = match fs::read_to_string(&options.input) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("failed to read {}: {error}", options.input.display());
            std::process::exit(1);
        }
    };

    let asm = match compile_to_riscv(&source) {
        Ok(asm) => asm,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };

    if let Err(error) = fs::write(&options.output, asm) {
        eprintln!("failed to write {}: {error}", options.output.display());
        std::process::exit(1);
    }
}

struct Options {
    input: PathBuf,
    output: PathBuf,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    match args.next().as_deref() {
        Some("-riscv") => {}
        Some(arg) => return Err(format!("expected -riscv, found {arg}")),
        None => return Err("missing -riscv flag".to_string()),
    }

    let input = args
        .next()
        .map(PathBuf::from)
        .ok_or_else(|| "missing input file".to_string())?;

    match args.next().as_deref() {
        Some("-o") => {}
        Some(arg) => return Err(format!("expected -o, found {arg}")),
        None => return Err("missing -o flag".to_string()),
    }

    let output = args
        .next()
        .map(PathBuf::from)
        .ok_or_else(|| "missing output file".to_string())?;

    if let Some(arg) = args.next() {
        return Err(format!("unexpected argument: {arg}"));
    }

    Ok(Options { input, output })
}

fn compile_to_riscv(source: &str) -> Result<String, String> {
    let source = format!("{RUNTIME_DECLS}\n{source}");
    let tokens = Lexer::tokenize(&source).map_err(|error| format!("lex error: {error}"))?;
    let unit = parse_comp_unit(tokens).map_err(|error| format!("parse error: {error}"))?;
    let ast = normalize_comp_unit(&unit);
    let analysis =
        analyze_normalized_comp_unit(&ast).map_err(|error| format!("semantic error: {error}"))?;
    let program = generate_program_with_analysis(&ast, analysis)
        .map_err(|error| format!("ir error: {error}"))?;
    generate_riscv_text(&program).map_err(|error| format!("backend error: {error}"))
}
