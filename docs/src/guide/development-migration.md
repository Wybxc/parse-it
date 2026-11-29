# Updating an existing 0.4 grammar

The workspace's minimum supported Rust version is 1.87. CI tests the
complete workspace, examples and doctests on 1.87.0 and current stable.
Breaking changes to released versions follow Semantic Versioning and are
described in the migration guides. Use the [0.3 migration](migration.md)
when updating from the 0.3 release line.

## Choose how to pass owned arguments

A strict `parse`, `parse_prefix`, `parse_stream`, or
`parse_syntax_once` takes the argument directly. Recovery and automatic
syntax repair may evaluate the entry more than once. Pass a cloneable
argument normally, or use `replay_argument` to make a new argument for each
attempt. A previous parameterized call to `parse_syntax` with a move-only
argument can use `parse_syntax_once` to retain its single-pass behavior.

```rust
use parse_it::{parse_it, replay_argument};

#[derive(Debug, PartialEq)]
pub struct Owned(usize);

parse_it! {
    #[parser]
    mod grammar {
        use super::Owned;
        type Lexer = parse_it::CharLexer;

        pub Word(value: Owned) -> Owned { 'a' Expect<';'> => value, }
    }
}

fn main() {
    let parser = grammar::Word::default();
    assert!(parser.parse_syntax_once("a;", Owned(3)).is_complete());
    assert_eq!(
        parser.parse_recovering("a", replay_argument(|| Owned(3))).output,
        Some(Owned(3))
    );
}
```

A named capture can move into `Rule(value)`, lend a reference with
`Rule(&value)`, or clone through `Rule(value.clone())`. Rust checks
later uses. Keep a shared reference or supply separate values when several
alternatives need the same owned value.

## Use recognition for successful syntax passes

Generated `parse_syntax` and `parse_syntax_once` skip actions that only
construct results during their strict pass. Place conditions for recognition
in predicates or fallible actions and use `RecognitionState` when matches
depend on managed mutations. Recovery still uses typed repair actions.
Handwritten `ParseIt` implementations can provide their own syntax methods.

## Adopt grammar namespaces where they help

Existing file fragments can move inside a `grammar name { ... }` namespace.
Mark reused rules and templates `pub` in that namespace and import them
where they are referenced. The [grammar reference](../reference/grammar.md)
describes private rules and `Output<Item>` result projections.
