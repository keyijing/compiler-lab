use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;
use lab::sema::analyze_comp_unit;

fn main() {
    let source = r#"
const int low = 1, high = 4;

int seed(int values[]) {
    *values = low;
    return *values;
}

int clamp(int value) {
    if (value < low) {
        return low;
    }
    if (value > high) {
        return high;
    }
    return value;
}
"#;

    let tokens = match Lexer::tokenize(source) {
        Ok(tokens) => tokens,
        Err(error) => {
            eprintln!("lex error: {error}");
            std::process::exit(1);
        }
    };

    let unit = match parse_comp_unit(tokens) {
        Ok(unit) => unit,
        Err(error) => {
            eprintln!("parse error: {error}");
            std::process::exit(1);
        }
    };

    let normalized = match analyze_comp_unit(&unit) {
        Ok((ast, _)) => ast,
        Err(error) => {
            eprintln!("semantic error: {error}");
            std::process::exit(1);
        }
    };

    println!("Source:\n{source}");
    println!("Frontend AST:\n{unit}");
    println!("Normalized semantic AST:\n{normalized}");
}
