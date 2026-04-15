use lab::frontend::lexer::Lexer;
use lab::frontend::parser::parse_comp_unit;
use lab::ir::generate_koopa_text_from_comp_unit;

fn main() {
    let source = r#"
const int limit = 3;

int add_one(int value) {
    return value + 1;
}

int bump_first(int values[]) {
    *values = add_one(*values);
    return *values;
}

int main() {
    int values[3];
    int i = 0;
    while (i < limit) {
        values[i] = add_one(i);
        i = i + 1;
    }
    return bump_first(values);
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

    let ir = match generate_koopa_text_from_comp_unit(&unit) {
        Ok(ir) => ir,
        Err(error) => {
            eprintln!("ir error: {error}");
            std::process::exit(1);
        }
    };

    println!("Source:\n{source}");
    println!("Koopa IR:\n{ir}");
}
