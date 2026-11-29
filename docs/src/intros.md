# Parse It

*Parse It is a user-friendly, opinionated parser generator for Rust.*

A parser turns structured input into something a program can use. A configuration parser turns text into settings; a compiler turns source code into a tree of expressions and declarations. In both cases there are two questions: **what does valid input look like, and what value should we produce when we recognize it?**

Parse It lets you answer those questions together. You describe the grammar in a compact notation inside the `parse_it!` macro, and write ordinary Rust expressions to construct the result. The macro generates Rust code implementing the parser.

## A taste of the language

Suppose that a command consists of one or more directions, written as `L` and `R`. We want the result to be a vector of Rust enum values, not a vector of characters.

```rust
use parse_it::{parse_it, ParseIt};

#[derive(Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
}

parse_it! {
    #[parser]
    mod grammar {
        use super::Direction;
        type Lexer = parse_it::CharLexer;

        pub Route -> Vec<Direction> {
            Step+ => self,
        }

        Step -> Direction {
            'L' => Direction::Left,
            'R' => Direction::Right,
        }
    }
}

let route = grammar::Route::default().parse("LRR").unwrap();
assert_eq!(route, vec![Direction::Left, Direction::Right, Direction::Right]);
```

Read `Step -> Direction` as “recognize a step and produce a `Direction`.” The part to the left of each `=>` says what to recognize; the part to the right says what to return. The `+` in `Step+` means one or more steps. `self` is the value captured by that expression.

There is no separate generated source file to maintain, no need to assemble an intermediate parse tree by hand, and no separate action language to learn. The value types are your own Rust types.

## What Parse It chooses for you

Many parsing libraries give you low-level operations and ask you to assemble them into an execution strategy. Parse It starts from the grammar. It makes a few choices deliberately:

- Alternatives are tried in source order (PEG-style ordered choice). Grammar order is meaningful.
- Punctuation written as a literal is normally recognized but not returned; rules normally return their values. You can override either convention.
- `parse` checks the entire input. Prefix matching is an explicit operation.
- Where possible, the generator checks the grammar and chooses an efficient execution strategy for you.

You can start with a character-by-character grammar and introduce a tokenizing lexer only when it helps. The names `ParseIt` and `LexIt` are the Rust interfaces for ordinary parsing and lexing. More advanced APIs support borrowing source text, reusable grammar templates, controlled recovery, and stateful parsing. None of those are prerequisites for writing a first parser.

## How to read this book

If you know Rust but have never written a parser, start with [Your first parser](getting-started.md). The learning chapters introduce one concept at a time: first grammar expressions and values, then lexers, recursive trees, composition, state, and errors.

If you are already building a grammar, use the [parser grammar reference](reference/grammar.md) or [runtime API reference](reference/runtime.md) to look up a particular operation. They are not intended as the first chapters of a tutorial.

If you are migrating from a released 0.3 version, start with [Migrating from 0.3 to 0.4](guide/migration.md). If you are interested in why the generator behaves as it does, the [semantics chapters](semantics/parser.md) and [Parser Calculus](blog/calculus.md) develop the underlying ideas separately from the usage guide.

## Version of this book

This edition describes the 0.4 development API at repository revision `7f06543`. It requires Rust 1.87 or later. The 0.4 development line is not a claim that a corresponding crate has been published. The next chapter shows how to use the pinned Git revision. Code examples use the API at that revision; proposed future syntax is not part of this book.
