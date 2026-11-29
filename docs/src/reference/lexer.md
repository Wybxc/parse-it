# Lexer grammar reference

The lexer reads UTF-8 source and produces a forward sequence of token events. The parser observes those events rather than directly operating on the lexer. See [From characters to tokens](../guide/lexing.md) for the first example.

## Lexer declarations

```rust,ignore
#[lexer]
mod lex {
    pub Tokens -> Token<'src> {
        r"\s+" => continue,
        r"[0-9]+" => Token::Number(self),
        r"\+" => Token::Punct,
    }
}
```

A lexer consists of ordered rules associating regex strings or a named lexer with Rust actions. Regex syntax is that of the regex dependencies (`regex-syntax` and `regex-automata`), not parser terminal syntax. Raw strings are convenient for escaping regex metacharacters. Generated pattern rules must match nonempty text; check EOF with `end` in a parser rather than emitting an unlimited zero-width regex token.

The default selector chooses the greatest matched byte length and, among ties, the earliest declared rule. `#[parse_it(lexer_match = "ordered")]` requests ordered matching for compatibility. `unreachable_lexer_rule` reports provably shadowed patterns. The lexer action's `self` is the matched source slice, not a parser capture aggregate.

## Actions and sublexers

| Construct | Meaning |
| --- | --- |
| `pattern => value` | Emit a token/value of the declared type |
| `pattern => continue` | Skip the match and continue scanning |
| `pattern => break` | Stop a sublexer (or end the applicable lexer invocation) |
| `pattern =>? result` | Fallible token construction |
| `OtherLexer => expr` | Include the named lexer's rules and transform its value |
| `lex!(Rule(args...))` | Run a sublexer, yielding an optional value |
| `lex_one!(Rule(args...))` | Run a sublexer, requiring a value |

A lexer can declare parameters for sublexer use. The named-inclusion form and the explicit call form are different: inclusion contributes rules to the selecting lexer; a call starts a nested invocation after a rule has matched. Included lexers cannot require arguments. Recursive inclusion is rejected. A nested lexer has its own selector and uses the caller's source cursor; an unfinished nested token can report an EOF error. When composing lexers, keep the distinction between the current matched text and the full returned token span.

For a tested example of a quoted string and nested lexer, consult [lexing.rs](https://github.com/Wybxc/parse-it/blob/117a662/parse-it/examples/lexing.rs).

## The `LexIt` interface

```rust,ignore
pub trait LexIt {
    type Token<'src>;
    fn new() -> Self;
    fn try_next<'src>(
        &mut self,
        input: &mut LexerInput<'src>,
    ) -> Result<Option<Self::Token<'src>>, LexError>;
}
```

The full trait also supplies `next`, a wrapper that discards errors. Use `try_next` for validation. `Ok(None)` ends the token stream; `Err` represents failure. The token may borrow source text, but should not borrow short-lived internal lexer storage. The parser buffers tokens and can inspect a token several times without invoking the lexer again.

`LexerInput<'src>` aliases `LexerState<'src>`. It provides `source()`, `offset()`, `lexeme()`, `span()`, `bump()`, and `is_empty()`. `bump()` reads one Unicode scalar and updates the matched range. `cursor()` and `advance_to_cursor()` support source-session-local checkpoints; never reuse a cursor from another input. `virtual_token()` marks an empty source range for a virtual token. The parser advances by token events, not just bytes.

A handwritten lexer may emit a finite run of virtual tokens (e.g. dedents at EOF). The runtime limits consecutive zero-byte events. `ModeStack<M>` is a helper for nested typed lexer modes; the initial mode remains available after attempts to pop. Stateful lexing is sequential and independent of speculative parser alternatives. Parser-directed mode changes are not a general feature of the shared token buffer.

## Errors and conversion

`LexError::new(kind, span)` constructs a lexical diagnostic. `with_message` supplies details; `unrecoverable` marks a stream that cannot resume. A recoverable lexer error may leave the cursor at the invalid character or advance over the invalid token. An unrecoverable error ends lexing; no-progress errors are unrecoverable. Parser recovery may skip recoverable events. A lexer that reaches EOF inside a token should report the failure, not signal a successful end of stream.

`parse_it::lexer::TryConvert<T>` converts a borrowed token to an owned result or source-borrowed value. The trait method is `fn try_convert(&self) -> Option<T>`. Copyable token values have an identity conversion; implement custom conversions when needed. Parser `<T>` terminals use this trait. Token patterns can extract copyable fields without allocating, including source references. Use explicit conversions when an owned field must be cloned or transformed.

## Selection versus implementation

The public contract is longest match, then declaration order. Do not depend on the automaton's internal representation or the number of explored states. The default longest matcher tries a bounded Dense DFA from regex-automata. Unsupported assertions and expensive builds use Thompson NFA. Both backends tabulate failed continuations within a source session. Use `#[parse_it(lexer_backend = "nfa")]` to select the reference backend or `lexer_backend = "embedded"` to request a bounded DFA image generated by the macro. Ordered matching has its own backend. See [Lexer selection and effects](../semantics/lexer.md) for the model and scoped complexity claim.
