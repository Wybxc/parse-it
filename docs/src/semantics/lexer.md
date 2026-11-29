# Lexer semantics

For an immutable source and a byte offset `i`, a lexer rule of index `j`
contributes a candidate `(j, k)` when its regex accepts the range `i..k`.
Both ends are UTF-8 boundaries. Assertions inspect the original source
around the candidate, including bytes before `i`. The default selector
maximizes `(k, -j)`. Only the selected rule runs its Rust action.

The selector and the action have separate observations. Selection returns
a lexer rule ID and a byte endpoint. An action may emit a token, skip the
matched text, stop a sublexer, or return a lexical failure. A lexer mode
or sublexer selects a compiled rule set before this process starts. The
child receives the same source cursor and its own rule priority order.

## Reusing failed extensions

The longest-match implementation visits configurations of the form
`(automaton state, absolute byte offset)`. After all paths have stopped,
a consuming configuration explored strictly after the last accepting
endpoint cannot reach an acceptance. Otherwise that continuation would
have produced a later endpoint. The scanner can omit this configuration
on a subsequent token scan. This is a Thompson NFA adaptation of the
failed-configuration tabulation described by Reps. [Maximal-munch tokenization in linear time](https://research.cs.wisc.edu/wpis/papers/toplas98b.pdf)

The table is scoped to one source session and compiled matcher. Its key
includes the absolute offset because assertions can inspect surrounding
source text. It stores configurations from long failed tails. Short
overruns cost a bounded amount per token. For a fixed automaton and a
forward scan, a long failed continuation is expanded once before its
entry can suppress later visits. The successful prefixes are disjoint
apart from token boundaries. This gives expected linear work in source
length with hash-table lookup and linear worst-case table space for a
fixed automaton. Rust actions, explicit cursor rewinds and switching
matchers introduce their own costs.

Cached and uncached scanners are compared on the same patterns and
sources. Tests compare rule IDs and endpoints and count expanded
configurations for repeated failed tails. Time and allocation measurements
appear in the [validation guide](../guide/validation.md).
