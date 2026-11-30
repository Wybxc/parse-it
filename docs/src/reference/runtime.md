# Runtime API reference

This chapter summarizes the public Rust interfaces for Parse It 0.4. [Rust API documentation](https://docs.rs/parse-it/0.4.0).

## Compatibility in 0.4

| Interface | Scope |
| --- | --- |
| `parse_it!`, `ParseIt`, `LexIt` | Main DSL and Rust interfaces for generated or handwritten lexers and parsers |
| `parser::ParseEntry` | Advanced protocol for executing a generated public rule on an existing input session |
| `ParserState`, `ParseInput`, `LexerInput` | Supported handwritten input and extension APIs |
| `SyntaxTree`, `GreenNode` | Lossless structure, traversal, positions, and diagnostics. Internal layout and pointer identity may change. |
| `SyntaxSession`, `defer_actions` | Experimental in 0.4. Reuse eligibility, counters, and deferred construction strategy may change. |
| `GroupMemo`, `DerivationArena`, other doc-hidden helpers | Internal protocol shared by the proc macro and generated code. Depend on the main `parse-it` crate. |

## Entry methods

| Operation | Return value | Position/effects |
| --- | --- | --- |
| `parse` | `Result<T, Error>` | Requires complete stream and commits on success |
| `parse_prefix` | `Result<Prefix<T>, Error>` | Matches a prefix and returns consumed range |
| `parse_stream` | `Result<T, Error>` | Advances an existing session on success |
| `check` | `Result<(), Error>` | Recognizes complete input; no committed transactional changes |
| `parse_recovering` | `ParseReport<T>` | Strict value pass, then typed recovery after an eligible failure |
| `parse_syntax` | `SyntaxTree<'src>` | Strict recognition trace, then typed recovery after an eligible failure |
| `parse_syntax_once` | `SyntaxTree<'src>` | Single strict recognition trace |

These contracts describe generated entries and the managed transaction policies. `SimpleState` retains speculative changes. A handwritten parser may override trait defaults. The default `check` constructs and discards a value. `parse` accepts trailing trivia skipped by the lexer. A successful prefix can leave tokens unread. No-progress failures, exhausted resource limits, and unrecoverable lexer errors end an attempt without a repair pass.

Ordinary generated rules implement `ParseIt` with `type Lexer: LexIt` and GAT `type Output<'src>`. The trait exposes `parse_stream<'src>(&self, &mut ParserState<'src, Self::Lexer>) -> Result<Self::Output<'src>, Error>` and `parse_complete` as an alias for `parse`. The output's source lifetime lets it borrow the input. Generated parameterized and managed rules expose the entry modes in the table as inherent methods. All three use the shared `ParseEntry` protocol.

For parameterized entries, append rule arguments after the source or existing session. For managed entries, use the suffix `_with_context`, `_with_state`, `_with_recognition`, or `_with` when several capabilities are present. Source-based calls list the context, construction state, and recognition state before the rule parameters, omitting any absent capability. For stream calls, install the environment with `session_with_state` or its equivalent, then pass the session and any rule arguments. `replay_argument(factory)` supplies fresh arguments to retrying methods. Cloneable values may be supplied directly. `parse_syntax_once` accepts a move-only value without retrying.

## `ParseEntry` for generic libraries

Import `parse_it::parser::ParseEntry` to use the protocol over an existing source session. Arguments are passed as a tuple, including `()` for an entry with no rule arguments.

```rust,ignore
pub trait ParseEntry<'src, L: LexIt, E: Environment = (), A = ()> {
    type Output;
    fn parse_rule(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<Self::Output, Failure>;
    // recognize_rule and convenience methods omitted
}
```

The `parse_rule` and `recognize_rule` methods evaluate within the caller's speculative transaction. Higher-level helpers (`parse_input`, `parse_prefix_input`, `parse_complete_input`, `check_input`, `recover_input`, `syntax_input`, `syntax_once_input`) manage the corresponding entry boundary. Retry helpers receive an argument-producing closure. For example, `check_input` recognizes the remaining stream with a supplied argument and leaves the caller's cursor in place.

```rust
use parse_it::{parse_it, parser::ParseEntry, CharLexer, ParserState};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Letters(count: usize) -> () { 'a'{count} => (), }
    }
}

let input = ParserState::<CharLexer>::new("aaa");
let rule = grammar::Letters::default();
assert!(rule.check_input(&input, (3,)).is_ok());
assert!(rule.check_input(&input, (2,)).is_err());
assert_eq!(input.offset(), 0);
```

See the trait documentation for full signatures. [ParseEntry](https://docs.rs/parse-it/0.4.0/parse_it/parser/trait.ParseEntry.html).

## Input positions and handwritten parsers

`ParserState<'src, L, E = ()>` is a cursor and speculative effect state over a shared token buffer. Create an ordinary session with `new(source)` or `with_limits(source, limits)`. The generated managed constructors install an environment. `ParseInput<'src, L = CharLexer>` is the alias used by handwritten external parsers without an additional environment.

| Method or type | Purpose |
| --- | --- |
| `cursor() -> Checkpoint` | Position tied to one input session |
| `offset()` | Byte offset after previously consumed input |
| `Checkpoint::token_index()` | Event index; distinct from a byte offset |
| `span_since(start)` | Matched source span since a same-session checkpoint |
| `source()` | Original source string |
| `parse_char`, `parse_str` | Match one token's exact lexeme |
| `parse_type` | Match using `TryConvert` |
| `parse_with` | Match a borrowed token with a conversion closure |
| `fork()` | Create a speculative cursor |
| `advance_to(&fork)` | Accept a compatible forward fork and its effects |
| `advance_to_cursor` | Advance to a same-session checkpoint |
| `is_empty()` | Test end of token stream |
| `discard_current()` | Advance over one token or recoverable lexical event during recovery |

A failed terminal match does not advance the original parser cursor. Checkpoints must not be used across sessions or to move a parser backwards. A speculative branch shares buffered input; it does not clone and rerun the lexer. Use nested transactions in last-in, first-out order. Arbitrary global Rust side effects are not rolled back by forking.

`ResourceLimits` bounds active rule invocations, consecutive virtual tokens, consecutive empty bounded-repeat successes, and committed zero-width repairs. Limit errors are not ordinary backtracking failures.

`parser.with_limits(limits)` wraps a generated ordinary entry in
`parse_it::parser::Configured<P>`. Its source-based methods and syntax
sessions use those limits through `ParseEntry`. When calling `parse_stream`
on an existing `ParserState`, configure that state at construction.

## Output and diagnostic types

| Type | Important fields or methods |
| --- | --- |
| `Span` | `start`, `end` (half-open UTF-8 bytes); `Span::empty(offset)` |
| `Spanned<T>` | `value`, `span` |
| `Prefix<T>` | `output`, `consumed` |
| `ParseReport<T>` | `output: Option<T>`, `errors: Vec<Error>` |
| `Error` | `span`, `kind()`, `expected()`, `found(source)`, `lexical()`, `repair()`, `skipped()`, `diagnostic()` |
| `Diagnostic` | Severity, classification, message, primary span, labels, expected items, optional repair; `render(source)` |
| `SourceLocation` | `at(source, offset)` for one-based line and Unicode scalar column |

`Error::new(span)` constructs a general error; `Error::semantic(span, message)` constructs a semantic diagnostic. Additional annotations can be attached with `with_label`. `IntoDiagnostic` converts errors from fallible actions. A custom diagnostic renderer should use structured data rather than parse the display string.

`ErrorKind` separates unexpected token, unexpected EOF, lexical failure, no progress, resource limits, semantic failure, predicate rejection and other errors. `Expected` describes an expected literal, character, token pattern, type, labeled rule, end of input or negative lookahead. `Failure` is the runtime control-flow type: mismatch, committed failure, or fatal failure. It can be converted into a user-facing `Error`; not all failures permit backtracking. `Repair` describes insertion, deletion, replacement, synchronization or custom recovery. An insertion has an empty source span. A report with no output retains committed repair diagnostics and the error that prevented completion.

## Managed state

`TransactionalState` defines a `Mark` type and methods `checkpoint`, `rollback` and `commit`. Nesting must be LIFO. Committing an inner mark retains enough information to roll back its parent. `RecognitionState` extends it with a stable snapshot identity.

| Policy | Rollback |
| --- | --- |
| `SimpleState<T>` | No-op; speculative changes intentionally remain |
| `CloneState<T>` | Restore the cloned mark |
| `TruncateState<T>` | Truncate appended values |
| `JournalState` | Undo operations recorded by `edit` |
| `DeferredState` | Discard deferred operations; apply them at outermost commit |

Full parsing commits only after its end check. `check` and syntax entries roll back their managed transactions on return according to the policy. Read-only context is fixed for the invocation. A mutable environment disables automatic rule memoization. General seed growth requires a grammar without mutable environments. See [effects semantics](../semantics/effects.md).

## Syntax trees and edits

`SyntaxTree` retains the source, root green node, diagnostics, completion status and dependency ranges. `GreenNode::children()` yields `SyntaxElement` values (node, token, error); `kind()` identifies a rule, including a qualified grammar name for namespaced rules. Leaf spans and token kinds describe matched, virtual, skipped or synthetic source structure. Concatenating the leaves' original source slices reconstructs the source; inserted leaves contribute no bytes.

The consumed range covers accepted events. The inspected range can extend farther, including probes and failed branches. `token_id(&SyntaxToken)` gives an identity only for eligible nonempty matched leaves belonging to that tree. Each tree borrows the source from its own revision.

| Operation | Contract |
| --- | --- |
| `tree.reparse_with(new_source, replaced, parser)` | Runs the callback for the new source, preserves matching token IDs and shares qualifying prefix nodes |
| `SyntaxSession::new(parser)` | Starts an editor session for a parser implementing `ParseIt` |
| `session.parse(source)` | Starts a fresh history and resets the reuse counts |
| `session.reparse(&previous, new_source, replaced)` | Applies one replacement. Passing the latest tree allows replay from the validated prefix. |
| `session.reuse()` | Returns `SyntaxReuse { lexer_matches, parser_rules }` for the latest update |

`replaced` is a half-open UTF-8 byte range in the old source. An invalid edit returns `SyntaxEditError::InvalidEdit` and leaves session history intact. A `reparse_with` callback returning a tree for a different source produces `SyntaxEditError::SourceMismatch`.

The experimental `SyntaxSession` guarantees the same syntax and diagnostics as a fresh evaluation for a valid edit under the documented lexer contract. Reuse counts and speed depend on the grammar and edit. Rule replay requires a replayable lexer and a successful strict recognition result from an eligible nonrecursive rule without parameters. With `CharLexer`, a rule that started in the unchanged suffix can also reuse its result with relocated bytes, event ranges and diagnostics. Generated lexers retain prefix reuse. Generated rules with effectful recognition or a runtime environment, and parser modules with debugging enabled or optimization disabled, use normal rule evaluation. Parameterized and managed entries can use `reparse_with` with a closure. See [Updating a syntax tree after an edit](../guide/syntax-edits.md).
