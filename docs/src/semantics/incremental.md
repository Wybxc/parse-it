# Which reads survive a source edit?

A parser can inspect beyond a match through lookahead, a failed
alternative or a lexer's longest-match search. An edit to any observed
input can invalidate the result. The consumed range answers where the
selected parse ended. The inspected range is evidence used for reuse.

A cross-revision cache key needs a source location and a validity
condition on those reads. For a shifted range, relative offsets can
describe the same dependency at its new position. Lexers whose token
boundaries depend on earlier input also need a validated restart or a
fresh scan to establish the new boundary.

`CharLexer` separates byte offsets from event indices. Each Unicode scalar
advances the event index by one and the byte offset by its UTF-8 width.
For a certified strict rule with contiguous character events, a green
subtree stores those widths, relative dependencies, and shared children.
The cached observation holds the subtree and a position. Relocation moves
the whole observation by its byte and event shifts. Positioned children
are built on demand. Plain mismatch hints are shifted separately. The
session uses ranges of consecutive stable token IDs when a revision keeps
whole runs of source leaves. [Rust analyzer syntax trees and Rowan](https://github.com/rust-lang/rust-analyzer/blob/master/docs/book/src/contributing/syntax.md).

A dependency crossing an edit invalidates that computation. Generated
lexers use prefix replay and ordinary recovery keeps positional syntax
events. The current cache visits its rule keys during invalidation, and
the token buffer still establishes the edited input's event stream.
Interval-indexed memo relocation is an approach to reducing that lookup
work. [Incremental Packrat Parsing](https://ohmjs.org/pubs/sle2017/incremental-packrat-parsing.pdf), [Fast Incremental PEG Parsing](https://people.seas.harvard.edu/~chong/abstracts/YedidiaC2021.html).

The runtime tests compare relocated and fresh trees, diagnostics, and
inspected ranges after UTF-8 edits. Pointer identity tests check that a
moved occurrence actually shares structure. [Syntax sessions](../guide/syntax-edits.md).
