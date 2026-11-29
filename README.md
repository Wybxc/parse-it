# Parse It

*A user-friendly, opinionated parser generator for Rust.*

The [Parse It book](docs/src/intros.md) starts with a runnable parser and
covers grammar composition, recovery, and syntax trees. Parse It supports
Rust 1.87 and later. Use the
[development migration guide](docs/src/guide/development-migration.md) to
update a grammar from an earlier 0.4 snapshot.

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

`ParseIt::parse` checks the complete token stream. Use `parse_prefix` to
match a prefix and get both the result and the consumed byte range.
`parse_stream` starts from an existing `ParserState`. Use `check` for
recognition, `parse_syntax` for a lossless tree, or
[`SyntaxSession`](docs/src/guide/syntax-edits.md) to reuse eligible work across
source edits.

Unbounded repetition (`*` and `+`) requires token progress on each successful
iteration. A virtual token advances the token index even when no bytes are
consumed. Generated lexers reject zero-width regexes. Use `end` to match
the end of the token stream.

Lexers implement `LexIt::try_next`. It returns `Ok(None)` at end of input
and a `LexError` with a kind and byte range on failure. The parser buffers
tokens across alternatives and lookahead, so a stateful lexer scans each
token once per input session. Token and parser outputs can borrow the
source with `'src`.

Use [grammar modules and templates](docs/src/guide/composition.md) to reuse
rules and infer the result of simple forwarding rules. The
[grammar reference](docs/src/reference/grammar.md) covers captures, spans,
bounded repetition, predicates, and fallible actions. The
[validation guide](docs/src/guide/validation.md) includes a Lua 5.4 front end,
conformance checks, and commands for comparing the lexer backends.

## Error reporting

`parse_complete` is an alias for `parse`. Both accept any trailing
trivia skipped by the lexer. A custom lexer defines the end of its token stream
by returning `Ok(None)` from `try_next`.

An `Error` provides a UTF-8 byte range in `span` and distinguishes an
unexpected token, unexpected EOF, and a lexical failure via `kind()`.
`expected()` lists the distinct expectations at the farthest failure,
and `found(source)` extracts the relevant text when present. Use
`Error::new(span)` to construct an error in a handwritten parser.

## Error recovery

Call `parse_recovering` to request a complete parse with grammar-defined
repairs. It tries a strict parse first and retries with recovery enabled
when the failure permits repair. Semantic actions can run again during the
retry. Choices keep a matching strict alternative and can extend a repetition
in that alternative if an item has an explicit recovery point. Use `^` to
commit the current alternative.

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
compile time. Direct and mutual left recursion are supported, including calls
after nullable prefixes. Left-recursive cycles through lookahead report a
grammar error.

Provably shadowed alternatives produce a warning by default. Set
`#[parse_it(lints = "deny")]` on the parser module to reject them, or
`#[parse_it(lints = "allow")]` to suppress the warning.

Farthest-failure diagnostics and rule-level synchronization follow research on
parsing expression grammars. Chumsky provides a Rust reference for explicit
recovery strategies. [Error Reporting in Parsing Expression Grammars](https://arxiv.org/abs/1405.6646),
[Syntax Error Recovery in Parsing Expression Grammars](https://arxiv.org/abs/1806.11150),
[Chumsky recovery](https://docs.rs/chumsky/latest/chumsky/recovery/index.html).
