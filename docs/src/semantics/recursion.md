# Greedy repetition and recursive seed growth

A left-associative operator chain can lower to a loop. A mutually
left-recursive component uses a seed at its starting token position.
The first success installs a seed, including a possible zero-width
success. A later candidate must consume strictly more tokens to replace
that seed. Recovery and committed failure still control which candidate
can be tried.

The successful end positions of one growing seed form a strictly
increasing sequence bounded by the number of events. That bounds the
number of replacements for a given invocation. It does not imply that
arbitrary changes to a seed preserve the same alternative or AST. For
example, an earlier alternative may become applicable only after a
different member of the component grows. Determinism relies on the
specified member order and tie policy.

Greedy repetition is governed by the same advance-or-stop discipline:
unbounded repetition stops on mismatch and treats a non-advancing success
as an error. The pure positive and negative probes can test these
operands without accepting their output. Managed probes additionally
roll back their speculative transactions.

The chosen behavior is exercised by recursion, cut, recovery and
deferred-construction integration tests.
[Left Recursion in Parsing Expression Grammars](https://arxiv.org/abs/1207.0443),
[Grammar reference](../reference/grammar.md#left-recursion).
