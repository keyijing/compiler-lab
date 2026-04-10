use lab::frontend::lexer::Lexer;

fn main() {
    let source = r#"const bool flag = true && false;
int answer = 0x2a;
if (flag) {
    return answer;
}
"#;

    println!("Source:\n{source}");
    println!("Tokens:");

    match Lexer::tokenize(source) {
        Ok(tokens) => {
            for token in tokens {
                println!("{}", token);
            }
        }
        Err(error) => {
            eprintln!("lex error at {}: {:?}", error.span, error.kind);
            std::process::exit(1);
        }
    }
}
