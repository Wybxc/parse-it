# What can a cache replay?

Consider a strict check that probes a later token, then accepts a shorter
match. Reusing its cursor alone hides the later read. A cache must either
preserve an observation in full or restrict the mode to a smaller
observation.

The pure model stores both successful and failed observations. A table
is valid when every supplied answer agrees with a fresh evaluation of
the corresponding input.

```coq
Definition memoized {A} (p : Parser A) (table : Input -> option (option (A * Input))) :=
  fun input => match table input with Some observed => observed | None => p input end.

Theorem memo_transparency {A} (p : Parser A) table :
  (forall input observed, table input = Some observed -> p input = observed) ->
  forall input, memoized p table input = p input.
Proof.
  intros Valid input. unfold memoized.
  destruct (table input) as [cached|] eqn:Cached; [symmetry; now apply Valid|reflexivity].
Qed.
```

The Rust runtime also observes diagnostics, inspected ranges and depth
limits. It retains those effects for eligible strict rule results.
For a mutable environment, a stateful cache would additionally need a
validated input state and replayable changes. Ordinary memoization
avoids replaying arbitrary state or Rust effects.
[Principled Stateful Parsing](https://arxiv.org/abs/1609.05365),
[Effects and execution modes](effects.md#6-effect-summaries-and-caching).
