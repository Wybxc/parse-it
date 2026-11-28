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

## Error reporting

Use `parse_complete` to parse a complete token stream, including any trailing
trivia skipped by the lexer. A custom lexer defines the end of its token stream
by returning `Ok(None)` from `try_next`.

An `Error` provides a UTF-8 byte range in `span` and distinguishes an
unexpected token, unexpected EOF, and a lexical failure via `kind()`.
`expected()` lists the distinct expectations at the farthest failure,
and `found(source)` extracts the relevant text when present. Use
`Error::new(span)` to construct an error in a handwritten parser.

## Error recovery

Call `parse_recovering` to request a complete parse with grammar-defined
repairs. It tries a strict parse first. On failure it retries with recovery
enabled, so semantic actions can run again.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub List -> Vec<Option<char>> {
            Item* => self,
        }

        #[recover(until(';'), with = None)]
        Item -> Option<char> {
            'a' ';' => Some('a'),
            'b' ';' => Some('b'),
        }
    }
}

let report = grammar::List::default().parse_recovering("a;?;b;");
assert_eq!(report.output, Some(vec![Some('a'), None, Some('b')]));
assert_eq!(report.errors.len(), 1);
assert_eq!(report.errors[0].found("a;?;b;"), Some("?"));
```

A recovery annotation applies after all alternatives of its rule fail. Supply
`with = expression` to produce a placeholder of the rule's output type.
`until(...)` consumes the first listed token at or after the error.
`before(...)` leaves a listed token for the enclosing rule, for example when a
list ends at `'}'`. Use either list or both. Synchronizers match whole token
lexemes, so use a character or a nonempty string. Recovery requires input
progress and can finish at EOF.

Each committed repair records an error with its discarded range in `skipped()`.
If the parser cannot complete, the report contains the fatal error and any
repairs already committed to the parse state. `output` is then `None`.

## Grammar lints

Parse It reports duplicate definitions, missing parser references, rules
without a base case, invalid repetitions, and unsupported left recursion at
compile time. Direct left recursion is supported, including calls after nullable
prefixes. Indirect left recursion and left recursion through lookahead report
a grammar error.

Provably shadowed alternatives produce a warning by default. Set
`#[parse_it(lints = "deny")]` on the parser module to reject them, or
`#[parse_it(lints = "allow")]` to suppress the warning.

Farthest-failure diagnostics and rule-level synchronization follow research on
parsing expression grammars. Chumsky provides a Rust reference for explicit
recovery strategies. [Error Reporting in Parsing Expression Grammars](https://arxiv.org/abs/1405.6646),
[Syntax Error Recovery in Parsing Expression Grammars](https://arxiv.org/abs/1806.11150),
[Chumsky recovery](https://docs.rs/chumsky/latest/chumsky/recovery/index.html).

## Planned features

- [x] Parser generation
- [x] Lexer generation
- [x] Error reporting
- [x] Error recovery
- [x] Grammar lints
