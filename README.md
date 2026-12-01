# Owl

A small interpreted scripting language, written in Rust, that enforces Rust's
ownership and borrowing rules at runtime. Built for the UZH Programming
Languages and Paradigms course (Fall 2026).

## Requirements

- Rust toolchain with edition 2024 support (Rust 1.85 or newer)

## Build

```sh
cargo build --release
```

## Usage

```sh
cargo run -- <file>            # run a program, print the value of its last expression
cargo run -- --ast <file>      # print the parsed program
cargo run -- --tokens <file>   # print the token stream
cargo run -- --help            # show usage
```

Without a file argument, Owl reads the program from standard input:

```sh
echo 'let x = 1 + 2; x * 3' | cargo run   # prints 9
```

## Examples

Example programs are in `example/`:

```sh
cargo run -- example/hello.owl
cargo run -- example/ownership.owl
cargo run -- example/borrowing.owl
```

`example/errors/` holds programs that break the ownership rules on purpose,
for example use after move, two mutable borrows at once, or a dangling
reference. Running one prints the error and exits with status 1.

## A taste of the language

```
fn shout(s) {
  s + "!"
}

let a = "hoot";
let b = a;          // `a` is moved into `b`
print(shout(b));    // `b` is moved into the function

let word = "owl";
print(*&word);      // borrowing does not move
```
