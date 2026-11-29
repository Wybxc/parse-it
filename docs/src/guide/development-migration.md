# Updating an existing 0.4 grammar

This guide covers changes within the unreleased 0.4 development line. A project coming from a published 0.3 version should first follow [Migrating from 0.3 to 0.4](migration.md).

The workspace's minimum supported Rust version is 1.87. CI is configured to test stable and 1.87.0. The important API changes in this snapshot concern rules with arguments, syntax construction, and modular grammars.

## Choose how arguments are supplied

A normal entry parses a source once. If its parameter is an owned value, the parser can consume that value. Recovery is different: it first tries a strict parse, then may retry with explicit repair enabled. The first attempt may already have consumed its arguments, even if it failed.

For cloneable arguments, pass the value as usual. For a move-only argument, supply a factory using `replay_argument`. The factory provides one argument per attempted pass. Prefer a factory that produces semantically equivalent inputs; a factory that returns a different language setting on each call can change the parse.

Here is a complete example with a deliberately non-`Clone` type:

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

The first call builds a tree with one strict pass. The second call can repair a missing semicolon and reconstruct the owned argument as needed.

| Entry | Argument policy |
| --- | --- |
| `parse`, `parse_prefix`, `parse_stream`, `check` | Direct argument |
| `parse_syntax_once` | Direct argument; no recovery retry |
| `parse_recovering`, `parse_syntax` | Cloneable argument or `replay_argument` factory |

The environment-suffixed versions use the same policy. A managed stream keeps the state borrow until it is dropped. The shared `ParseEntry` protocol is available for generic code that works with a session and a tuple of arguments; you do not have to import it to use the generated convenience methods.

## Revisit dependent captures

Previously, a named capture used as a later rule argument generally had to be `Copy`. A simple named capture now owns its value. The following examples use normal Rust ownership:

```rust,ignore
Consume(value)          // move or copy
Inspect(&value)         // borrow
Consume(value.clone())  // explicitly make another value
```

Prefer borrowed arguments when multiple speculative alternatives need the same value. A rule consuming a move-only argument should have one production. If you destructure a capture early but still consume the full aggregate through `self`, the relevant parts may still need `Copy`.

## Revisit actions used by syntax entries

Generated `parse_syntax` and `parse_syntax_once` now trace recognition during the initial strict pass. This lets the parser build a concrete syntax tree without constructing an unnecessary AST. A repair pass may still need to execute typed actions, including recovery fallbacks.

Do not depend on an ordinary AST action running just because a syntax entry was invoked. Move recognition conditions into predicates, fallible actions, or RecognitionState. Use a managed policy for state changes; handwritten `ParseIt` implementations may define their own syntax methods.

## Organize large grammars when it helps

Existing file fragments do not have to change. If private helper names collide, put the fragments in separate grammar namespaces, mark shared rules or templates `pub`, and import them where needed. See [Reusable and modular grammars](composition.md). Template authors can use `Output<Item>` to project a supplied grammar parameter's result type.

The examples in this guide use the grammar namespace and projection syntax actually implemented by revision `7f06543`.
