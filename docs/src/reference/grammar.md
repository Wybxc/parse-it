# Grammar semantics

## Recognition and values

A successful expression may advance the token index and produces zero or more
ordered capture slots. A single slot materializes as its Rust value. Multiple
slots materialize as a flat tuple. A tuple returned by a called rule occupies
one slot.

| Expression | Default capture |
| --- | --- |
| Character or string literal | None |
| Rule call or typed terminal | One value |
| Token pattern | Its bound variables in pattern order |
| Lookahead, cut, `empty`, or `end` | None |
| `Spanned<P>` or `Lexeme<P>` | One value |

`@P` keeps natural values and enables literals inside a group or choice.
`~P` discards all its slots. `name:P` binds the expression's materialized
value and keeps a bare literal when it has no natural capture. Named
groups, choices and repetitions materialize their own values. Names
inside a choice or repetition stay inside that expression. An outer
binding such as `items:(',' Item)*` names the aggregate result.

The action's `self` is the aggregate of all capture slots. Use a named
capture for individual slots. If an action consumes both `self` and a
named slot, that slot must be `Copy`.

Anonymous sequence grouping preserves capture order. Ordered choice
selects the first matching branch. Reordering branches or distributing a
following sequence over them can change which input is accepted. Rust
checks the concrete types of corresponding choice slots.

## Repetition

`P?` materializes captured values as `Option`. `P*`, `P+`, `P{n}` and
`P{m,n}` produce a `Vec` of each iteration's materialized value. Silent
repetition counts iterations without allocating a vector. Finite repetition
can match zero-width expressions. A successful unbounded iteration must
advance a token index.

## Semantic actions and spans

`P if condition => expr` backtracks when the predicate returns false.
`P =>? expr` converts a Rust `Result` using `IntoDiagnostic`. A semantic
error propagates through normal alternatives, optional expressions, and
repetition. An explicit recovery rule may handle it. Lexers also support
`=>?` for fallible token construction.

`Spanned<P>` returns `Spanned { value, span }`. `Lexeme<P>` returns a
borrowed slice of the original source. For consuming matches the span starts
at the first token and ends at the last, including any intervening trivia.
A match with no input events has an empty span at its starting byte boundary.

Semantic actions participate in speculative parsing. Keep their effect on
recognition confined to explicit predicates and fallible actions.
