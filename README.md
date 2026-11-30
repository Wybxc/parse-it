# Parse It

*A user-friendly, opinionated parser generator for Rust.*

Define lexers and grammars in Rust. Generate typed parsers that can borrow from
the source, recover from errors, and retain the original text in a syntax tree.

## Installation

Parse It 0.4 supports Rust 1.87 and later. Follow the [Parse It book](docs/src/intros.md)
for a first parser or the [migration guide](docs/src/guide/migration.md) for the
upgrade from 0.3. [Rust API documentation](https://docs.rs/parse-it/0.4.0).

```sh
cargo add parse-it
```

## Example

This small configuration language parses named settings and left-associative
addition. The AST borrows names from the source and keeps integer literals as
checked Rust values. One grammar template handles the list of settings.

```rust
use parse_it::{parse_it, ParseIt};

pub enum Token<'src> {
    Name(&'src str),
    Number(&'src str),
    Punctuation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Expr<'src> {
    Name(&'src str),
    Number(u32),
    Add(Box<Self>, Box<Self>),
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"[a-z_][a-z_0-9]*" => Token::Name(self),
            r"[0-9]+" => Token::Number(self),
            r"[+=();]" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::{Expr, Token};

        type Lexer = super::lex::Tokens;

        pub Config -> Vec<(&'src str, Expr<'src>)> { Entries<Setting> => self, }

        Entries<Item> -> Vec<Item::Output> { SeparatedTrailing<Item, ';'> => self, }
        Setting -> (&'src str, Expr<'src>) { Token::Name(name) '=' ^ value:Sum => (name, value), }

        Sum -> Expr<'src> {
            lhs:Sum '+' ^ rhs:Atom => Expr::Add(Box::new(lhs), Box::new(rhs)),
            Atom => self,
        }

        #[label("an identifier, integer, or parenthesized expression")]
        Atom -> Expr<'src> {
            Token::Name(name) => Expr::Name(name),
            Token::Number(digits) =>? digits.parse::<u32>().map(Expr::Number),
            '(' Sum ')' => self,
        }
    }
}

fn main() {
    let parser = grammar::Config::default();
    let source = "base = 2; total = base + 3 + 4";
    println!("{:#?}", parser.parse(source).unwrap());

    let incomplete = "total = base + ";
    let error = parser.parse(incomplete).unwrap_err();
    println!("{}", error.diagnostic().render(incomplete));
}
```

Run the [configuration example](parse-it/examples/config.rs) with
`cargo run -p parse-it --example config`. The [JSON example](parse-it/examples/json.rs)
checks a complete data format against JSONTestSuite. The [Lua 5.4 example](parse-it/examples/lua.rs)
shows a larger grammar split across files. [Examples and validation](docs/src/guide/validation.md).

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
