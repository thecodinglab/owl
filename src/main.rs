use std::{env, fs, io, process::ExitCode};

use owl::{error::Error, interpreter::Interpreter, lexer::Lexer, parser::Parser};

const USAGE: &str = "\
Owl — a small scripting language with Rust's ownership and borrowing rules

Usage:
  owl                  start the interactive REPL
  owl <file>           run a program and print the value of its last expression
  owl --ast <file>     print the parsed program (fully parenthesised)
  owl --tokens <file>  print the tokens of a program
  owl --help           show this message
";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Tokens,
    Ast,
    Eval,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    cli(args)
}

fn cli(args: Vec<String>) -> ExitCode {
    let mut mode = Mode::Eval;
    let mut file = None;
    for arg in args {
        match arg.as_str() {
            "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--ast" => mode = Mode::Ast,
            "--tokens" => mode = Mode::Tokens,
            _ if file.is_some() => {
                eprintln!("error: expected a single file\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => file = Some(arg),
        }
    }

    let (path, source) = match file {
        Some(file) => {
            let source = fs::read_to_string(&file);
            (file, source)
        }
        None => ("<stdin>".to_string(), io::read_to_string(io::stdin())),
    };
    let source = match source {
        Ok(source) => source,
        Err(err) => {
            eprintln!("error: cannot read `{path}`: {err}");
            return ExitCode::FAILURE;
        }
    };
    run(&path, source, mode)
}

fn run(path: &str, src: String, mode: Mode) -> ExitCode {
    let report = |err: Error| -> ExitCode {
        eprint!("{}", err.render(path, &src));
        ExitCode::FAILURE
    };

    let lexer = Lexer::new(&src);

    if mode == Mode::Tokens {
        for token in lexer {
            match token {
                Ok(token) => println!("{}", token),
                Err(err) => return report(err),
            }
        }
        return ExitCode::SUCCESS;
    }

    let tokens = match lexer.collect::<Result<Vec<_>, _>>() {
        Ok(tokens) => tokens,
        Err(err) => return report(err),
    };
    let mut parser = Parser::new(tokens);
    let program = match parser.parse() {
        Ok(program) => program,
        Err(err) => return report(err),
    };

    if mode == Mode::Ast {
        println!("{:?}", program);
        return ExitCode::SUCCESS;
    }

    let mut interpreter = Interpreter::new();
    match interpreter.run(&program) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(err) => report(err),
    }
}
