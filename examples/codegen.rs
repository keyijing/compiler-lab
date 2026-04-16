use lab::backend::generate_riscv_text;
use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;
use lab::ir::generate_program_with_analysis;
use lab::sema::{analyze_normalized_comp_unit, normalize_comp_unit};

fn main() {
    let source = r#"
const int base = 10;

int add(int lhs, int rhs) {
    return lhs + rhs;
}

int main() {
    int x = 1;
    int y = 2;
    int z = add(x, y);
    if (z < base) {
        z = z * 2;
    } else {
        z = z - 1;
    }
    return z;
}
"#;

    let asm = match compile_to_riscv(source) {
        Ok(asm) => asm,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };

    println!("Source:\n{source}");
    println!("RISC-V Assembly:\n{asm}");
}

fn compile_to_riscv(source: &str) -> Result<String, String> {
    let tokens = Lexer::tokenize(source).map_err(|error| format!("lex error: {error}"))?;
    let unit = parse_comp_unit(tokens).map_err(|error| format!("parse error: {error}"))?;
    let ast = normalize_comp_unit(&unit);
    let analysis =
        analyze_normalized_comp_unit(&ast).map_err(|error| format!("semantic error: {error}"))?;
    let program = generate_program_with_analysis(&ast, analysis)
        .map_err(|error| format!("ir error: {error}"))?;
    generate_riscv_text(&program).map_err(|error| format!("backend error: {error}"))
}
