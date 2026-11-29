# Runtime API reference

This chapter summarizes the public Rust interfaces used with generated grammars. For exact signatures of all fields and helpers, the source and rustdoc are authoritative at the book's revision. `ParseIt`, `LexIt`, and `parse_it!` are the main interfaces; `ParseEntry` is the shared execution protocol for advanced callers.

## Entry methods

| Operation | Return value | Position/effects |
| --- | --- | --- |
| `parse` / `parse_complete` | `Result<T, Error>` | Requires complete stream; commits on success |
| `parse_prefix` | `Result<Prefix<T>, Error>` | Matches a prefix and returns consumed range |
| `parse_stream` | `Result<T, Error>` | Advances an existing session on success |
| `check` | `Result<(), Error>` | Recognizes complete input; no committed transactional changes |
| `parse_recovering` | `ParseReport<T>` | Strict pass, then explicit recovery if appropriate |
| `parse_syntax` | `SyntaxTree<'src>` | Strict recognition trace, then typed recovery if necessary |
| `parse_syntax_once` | `SyntaxTree<'src>` | Single strict pass |

These contracts describe generated entries and the managed transaction policies. `SimpleState` is deliberately not rollback-capable. A handwritten parser may override trait defaults; the default `check` constructs and discards a value. `parse` accepts trailing trivia skipped by the lexer. A successful prefix can leave tokens unread.

Ordinary generated rules implement `ParseIt` with `type Lexer: LexIt` and GAT `type Output<'src>`. The trait exposes `parse_stream<'src>(&self, &mut ParserState<'src, Self::Lexer>) -> Result<Self::Output<'src>, Error>`. The output's source lifetime lets it borrow the input. Generated parameterized and managed rules expose inherent convenience methods rather than all sharing the ordinary `ParseIt` implementation.

For parameterized entries, append rule arguments after the source (or existing session). For managed entries, use the suffix `_with_context`, `_with_state`, `_with_recognition`, or `_with` when several capabilities are present. Arguments are ordered context, construction state, recognition state, then rule parameters. A corresponding `session_with_state` (or environment suffix) constructs a session that borrows the environment. `replay_argument(factory)` supplies fresh arguments to retrying entry methods; cloneable values may be supplied directly. `parse_syntax_once` accepts a move-only value without retrying.

## `ParseEntry` for generic libraries

The protocol works over an existing source session and a tuple of value arguments:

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

The `parse_rule` and `recognize_rule` methods evaluate within the caller's speculative transaction. Higher-level helpers (`parse_input`, `parse_prefix_input`, `parse_complete_input`, `check_input`, `recover_input`, `syntax_input`, `syntax_once_input`) manage the corresponding entry boundary. Retry helpers receive an argument-producing closure. Ordinary users need not use this trait. See [entry.rs](https://github.com/Wybxc/parse-it/blob/117a662/parse-it/src/entry.rs) for the complete definition.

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

Full parsing commits only after its end check. `check` and syntax entries roll back their managed transactions on return according to the policy. Read-only context is fixed for the invocation. Mutable environments use conservative automatic memoization and general seed growth rejects them. See [effects semantics](../semantics/effects.md).

## Syntax trees and edits

`SyntaxTree` retains the source, root green node, diagnostics, completion status and dependency ranges. `GreenNode::children()` yields `SyntaxElement` values (node, token, error); `kind()` identifies a rule, including a qualified grammar name for namespaced rules. Leaf spans and token kinds describe matched, virtual, skipped or synthetic source structure. Concatenating the leaves' original source slices reconstructs the source; inserted leaves contribute no bytes.

The consumed range covers accepted events. The inspected range can extend farther, including probes and failed branches. `token_id(&SyntaxToken)` gives an identity only for eligible nonempty matched leaves belonging to that tree. `reparse_with(new_source, old_replaced_span, parser)` validates the edit, reparses, preserves matching source-token IDs and shares qualifying prefix green nodes. Invalid edits or a callback returning a different source produce `SyntaxEditError`. `SyntaxSession` can also reuse validated, effect-free computations before the edit. For runnable examples, see [Updating a syntax tree after an edit](../guide/syntax-edits.md).
