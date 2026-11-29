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

The incremental packrat papers show how to move memo entries beyond an
edit. For `CharLexer` the number of Unicode scalars and the number of
bytes in a replacement give two independent shifts. A rule beginning
in the unchanged suffix can relocate both its trace and its plain
mismatch hints. A rule whose dependency crosses the edited region
is reevaluated. The session retains entries used in the current revision
to limit the amount of historical trace it keeps.

Generated lexers keep prefix replay. Research on broader reuse needs
to account for lexers with modes, virtual tokens, or context-dependent
token boundaries. The runtime tests compare node structure, diagnostics
and dependency ranges with a fresh evaluation after UTF-8 edits.
[Incremental Packrat Parsing](https://ohmjs.org/pubs/sle2017/incremental-packrat-parsing.pdf),
[Fast Incremental PEG Parsing](https://people.seas.harvard.edu/~chong/abstracts/YedidiaC2021.html),
[Syntax sessions](../guide/syntax-edits.md).
