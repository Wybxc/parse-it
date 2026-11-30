# Migrating from 0.3 to 0.4

This guide is for an existing 0.3 project. If you are starting a new project, follow [Your first parser](../getting-started.md) instead. Parse It 0.4 uses complete parsing by default, defines flat capture shapes, and supports values borrowed from the original source.

Before updating, keep a copy of your existing tests. In particular, test valid inputs, valid prefixes with invalid tails, whitespace, Unicode, and malformed inputs that used to be accepted. Use Rust 1.87 or later and update the dependency.

```sh
cargo add parse-it@0.4
```

## 1. Decide whether you mean a whole input or a prefix

In 0.3, `parse` could succeed after consuming only a prefix. In 0.4 it checks the complete token stream. 0.4 also provides `parse_complete` as an alias. If you deliberately accept a prefix, migrate that call explicitly.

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

`parse_stream` remains available when your caller controls an existing session. Complete parsing accepts trailing trivia that a lexer skips; it does not accept unrecognized extra tokens.

## 2. Review capture types

The capture model now uses flat slots. If three called rules return `A`, `B`, and `C`, the aggregate `self` is `(A, B, C)` instead of the older nested `((A, B), C)`. A tuple produced by a single called rule is still one value. Review tuple destructuring in action bodies.

Typed terminals such as `<u64>` now capture their value by default. Literals remain silent. `@` explicitly keeps natural values, and `~` discards captures. If a typed terminal was used only as a matching condition, change it to `~<u64>`. Read [capture conventions](captures.md) for the complete model.

## 3. Update token matching and borrowed output

`LexIt::Token<'src>` and `ParseIt::Output<'src>` can depend on the source lifetime. Replace the former lexer lifetime spelling `'lex` with `'src`. Ordinary owned outputs still work without a lifetime in the DSL.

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
fn main() {
    let source = String::from("hello");
    let word = grammar::Word::default().parse(&source).unwrap();
    assert_eq!(word, "hello");
}
```

For a handwritten `ParseIt` implementation, replace `type Output = T` with `type Output<'src> = T` (or a lifetime-dependent type) and update `parse_stream` accordingly.

The parser now buffers tokens. Terminal patterns extract values from borrowed tokens, so `Copy` fields such as source references work without cloning. For an owned value that needs conversion, implement `parse_it::lexer::TryConvert<T>` on the token and use `<T>` explicitly. The conversion still takes `&self`. A handwritten closure passed to `ParserState::parse_with` now receives a borrowed token and leaves the input position unchanged on mismatch. A parser checkpoint is now a `Checkpoint` tied to its session. Change a handwritten `memorize` table to `Memo<Checkpoint, T>`. Ordinary AST rules no longer have a blanket `Clone` bound; eager seed-growing left-recursive rules use cloneable outputs. The [effects chapter](../semantics/effects.md) describes the opt-in derivation path for move-only values.

## 4. Update handwritten lexers

Implement `LexIt::try_next(&mut self, &mut LexerInput<'src>)` rather than implementing the old infallible `next`. Return `Ok(Some(token))` for a token, `Ok(None)` for end of stream, or `Err(LexError)` for invalid input. The parser no longer needs to clone a lexer to backtrack. One lexer instance feeds a shared buffer.

Pattern lexers must consume nonempty text. Remove zero-width regex EOF markers such as `r"$"` and use `end` in the parser. A handwritten lexer may emit a finite sequence of virtual tokens at one byte offset using the input's virtual-token support. Progress in the parser is measured in events, not just bytes. See the [lexer reference](../reference/lexer.md) for the error and state contracts.

## 5. Review lexer priority

The default changes from ordered regex matching to longest match. If `if` appears before the identifier regex, the input `if` is a keyword while `ifdef` is a single identifier. Among equally long matches the earlier rule wins.

If an old grammar depends on ordered matching, temporarily select it with:

```rust,ignore
#[lexer]
#[parse_it(lexer_match = "ordered")]
mod lex {
    // existing lexer rules
}
```

Review keyword rules, overlapping regexes, and escaped punctuation before switching to the new default. `lex!` reads an optional sublexer value; `lex_one!` requires a value. Use `ModeStack` in a handwritten stateful lexer when it helps model nested modes.

## 6. Review failure handling and recovery

Lexical errors are no longer ordinary mismatches that alternatives, optional expressions, or repetition may silently swallow. `=>?` expresses a semantic failure; `if` expresses a condition that permits backtracking. Use `^` only after a distinguishing prefix. Existing `#[recover(...)]` synchronization rules still work; use the explicit `Expect` family for targeted token repairs. Recovery tries to preserve a strict alternative when possible.

If your grammar produces multiple errors, compare both the output and diagnostic spans after migration. A recovered value is not proof that the source was valid. See [Reporting and recovering from errors](errors.md).

Handwritten direct left recursion can still use `left_rec` with
`Memo<Cursor, Option<T>>`. Create a memo for the input session and pass the
same memo to recursive calls. The [runtime reference](../reference/runtime.md)
describes the shared parser protocol for generated rules.

## 7. Choose the new execution modes deliberately

`check` can skip AST construction. `parse_syntax` produces a lossless tree. Use `parse` to request the output and its ordinary construction actions. Use predicates, fallible actions, and RecognitionState for decisions that determine acceptance. Use a transactional construction state for managed effects, with the policy that matches your application.

Use `#[parse_it(optimize = false)]` as a diagnostic comparison when you suspect a generated optimization is affecting behavior. It disables automatic literal dispatch, memoization, and syntax rule replay. Required parsing algorithms such as seed growth still run.
