# Migrating from 0.3 to 0.4

## Parse a whole document or a prefix

```rust
use parse_it::{parse_it, ParseIt, Span};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Greeting -> () { 'h' 'i' => (), }
    }
}

let parser = grammar::Greeting::default();
assert!(parser.parse("hi!").is_err());
let prefix = parser.parse_prefix("hi!").unwrap();
assert_eq!(prefix.consumed, Span { start: 0, end: 2 });
```

Use `parse_complete` as an alias for `parse`. Use `parse_stream` to invoke a rule
at an existing parser checkpoint.

## Borrow outputs from the source

The associated type is now `Output<'src>`. Write `'src` in lexer token and
parser output types. Replace the former lexer lifetime spelling `'lex`.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[lexer]
    mod lex {
        pub Words -> &'src str { r"[a-z]+" => self, }
    }

    #[parser]
    mod grammar {
        type Lexer = super::lex::Words;
        pub Word -> &'src str { word:<&'src str> end => word, }
    }
}

let source = String::from("hello");
let word = grammar::Word::default().parse(&source).unwrap();
assert_eq!(word, "hello");
```

Ordinary rule outputs can be move-only. For a buffered token, Rust patterns
can extract copyable fields, including references to the source. Use
`TryConvert<T>` on the token to make ownership conversion explicit when a
field must be cloned or transformed.

## Implement a handwritten lexer

Implement `LexIt::try_next` with `&mut self`. The lexer instance is shared
by the token buffer, which calls it once per input event. Return `Ok(None)`
at EOF. Pattern lexers must match a nonempty lexeme. Use `end` in a parser
to check EOF. A handwritten lexer can emit a finite run of virtual tokens
at one source offset, for example to represent indentation.

Use `LexError::new` to create structured lexical failures. A recoverable
error may leave the input at the invalid character or advance it past the
invalid token. Use `unrecoverable()` if scanning cannot resume.

## Predictable failures and recovery

`^` commits the current choice after a distinguishing prefix. Choices
inside that branch still backtrack within their own boundaries. Lookahead
uses strict parsing and never commits an enclosing branch.

A lexical failure propagates through choices, optional expressions and
repetition. Recovery annotations can synchronize past recoverable lexical
events. Recovery chooses a strict alternative first. An explicitly
recoverable item may extend a repetition inside that selected branch.

## Use flat captures

Sequences collect captures in one flat tuple. A called rule still occupies
one slot when it returns a tuple. Typed terminals such as `<T>` capture
their values by default. Use `@` to keep literal terminals and `~` to
discard a value. See the [grammar semantics](../reference/grammar.md) for
the rules for grouping and repetition.

## Longest lexer match

Generated lexers choose the rule matching the most bytes at the current
position. If multiple rules match that length, the first declared rule
wins. Place a keyword before the identifier rule to recognize the keyword
and still accept longer identifiers with the same prefix.

Use `#[parse_it(lexer_match = "ordered")]` on a lexer module while migrating
from ordered regex matching. `lex!(Rule)` reads an optional token from a
sublexer and `lex_one!(Rule)` requires one. Stateful handwritten lexers can
use `parse_it::lexer::ModeStack` for nested modes.

## Check syntax or build a tree

Use `check` for whole-input recognition and `parse_syntax` for a concrete
syntax tree with trivia and recovery diagnostics. Keep semantic decisions
in predicates and fallible actions so recognition can omit ordinary AST
construction. Managed state changes follow the transaction rules in the
[grammar reference](../reference/grammar.md).

Memo tables are scoped to an invocation. Ordinary output construction has
no blanket `Clone` bound. Seed-growing rules still require cloneable outputs
and compatible effects. Use `#[parse_it(optimize = false)]` to compare literal
dispatch and automatic memoization with the plain backend.
