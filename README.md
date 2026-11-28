# Parse It

*A user-friendly, opinionated parser generator for Rust.*

## Example

```rust
use parse_it::{ParseIt, parse_it};

#[derive(Debug, Clone)]
pub enum Instr {
    Left,
    Right,
    Incr,
    Decr,
    Read,
    Write,
    Loop(Vec<Self>),
}

parse_it! {
    #[parser]
    mod parse {
        use super::Instr;

        type Lexer = parse_it::CharLexer;

        pub Brainfuck -> Vec<Instr> {
            Primitive* => self,
        }

        Primitive -> Instr {
            '<' => Instr::Left,
            '>' => Instr::Right,
            '+' => Instr::Incr,
            '-' => Instr::Decr,
            ',' => Instr::Read,
            '.' => Instr::Write,
            '[' Primitive+ ']' => Instr::Loop(self)
        }
    }
}

fn main() {
    let parser = parse::Brainfuck::default();
    let src = "--[>--->->->++>-<<<<<-------]>--.>---------.>--..+++.>----.>+++++++++.<<.+++.------.<-.>>+";
    let instrs = parser.parse(src).unwrap();
    println!("{:?}", instrs);
}
```

`ParseIt::parse` can succeed after matching a prefix of its input. To check
whether any source bytes remain, call `parse_stream` with a `ParserState` and
check `ParserState::is_empty()` after a successful parse.

Repetitions (`*` and `+`) count only matches that consume input. A match that
leaves the byte offset unchanged ends the repetition. Obvious cases, such as
repeating a lookahead or an optional expression, are rejected at compile time.

Use `LexIt::try_next` to read tokens with lexical errors. It returns `Ok(None)`
at the end of the token stream and a `LexError` with a byte range on failure.
The generated lexer reports an unmatched UTF-8 character at its input offset.
An unfinished token that reaches EOF has an empty error range at EOF.

## Planned features

- [x] Parser generation
- [x] Lexer generation
- [ ] Error reporting
- [ ] Error recovery
- [ ] Grammar lints
