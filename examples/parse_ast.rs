use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;

fn main() {
    let source = r#"
const int limit = 3;

int add(int lhs, int rhs) {
    return lhs + rhs;
}

int first(int values[]) {
    return *values;
}

int main() {
    int values[3];
    values[0] = limit;
    int value = add(first(values), 2);
    if (value > 3) {
        return value;
    }
    return 0;
}
"#;

    let tokens = match Lexer::tokenize(source) {
        Ok(tokens) => tokens,
        Err(error) => {
            eprintln!("lex error: {}", error);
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

    println!("Source:\n{source}");
    println!("AST:\n{unit}");
}
