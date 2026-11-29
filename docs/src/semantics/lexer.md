# Lexer selection and effects

A lexer grammar is not just a collection of regular expressions. It also specifies how to choose one match when several rules apply, and what to do with the selected text. The distinction is essential when optimizing a lexer: changing the automaton is harmless only if it preserves the selection and action semantics.

## 1. Choosing a match

Take a keyword `if` and an identifier pattern `[a-zA-Z_][a-zA-Z_0-9]*`. At the beginning of `ifdef`, both patterns can match a prefix. Choosing the first successful rule would emit `if` followed by `def`, which is usually not the intended tokenization. Longest match instead selects the entire identifier. On exactly `if`, both rules have equal-length matches and the earlier rule wins.

Let `s` be an immutable UTF-8 source, `i` a byte boundary, and `R_j` the regex of rule number `j` (ordered by declaration). Define the candidate set

```text
M(s, i) = { (j, k) | R_j accepts the slice s[i..k] at its actual source location }
```

The candidate endpoints are UTF-8 boundaries. Assertions inspect the original source around the slice, including text before `i` and after `k`. Among candidates, the default selector maximizes `(k, -j)` lexicographically: the greatest endpoint, then the smallest rule number. If there is no candidate, the lexer reports an error or reaches EOF according to the input and invocation contract.

Generated lexer patterns must consume nonempty text. EOF is represented by the lexer result, not by an unlimited zero-width regex token. Handwritten lexers may emit a bounded run of virtual events.

## 2. Selection is not action execution

After selecting `(j,k)`, the lexer evaluates the action of rule `j` once for that selection. An action may emit a value, skip text, stop a nested invocation, report a lexical error, or delegate to a sublexer. Rule inclusion contributes patterns to the current selector; a sublexer call invokes a separate selector from the current source position. A mode stack selects a rule set rather than changing the meaning of the longest-match operation itself.

Separating selection from action execution prevents speculative regex candidates from producing user-visible side effects. The parser shares a forward token buffer across its forks, so parsing alternatives do not rerun the selected lexer action for an already buffered event. Arbitrary rewinds, stateful actions, and mode transitions have their own costs and contracts.

## 3. A subtle performance problem

A Thompson NFA can represent several active automaton states at once. Starting at the current offset, the matcher explores transitions as it reads bytes. It remembers the last accepting endpoint. If the automaton later becomes unable to continue, it returns that last acceptance rather than the last byte inspected.

That last detail creates a potential quadratic cost even with an efficient per-byte matcher. Suppose the rules are

```text
0: a*b
1: a
```

and the input is `aaaa`, with no `b`. At the first offset, the scanner must look for a possible `b` all the way to EOF before concluding that rule 1 wins. It emits just one `a`. From the second offset the same nonaccepting tail may be explored again.

```text
start 0: a a a a  -> accept first a
start 1:   a a a  -> accept first a
start 2:     a a  -> accept first a
start 3:       a  -> accept first a
```

For `n` bytes, the cumulative work can be proportional to `n + (n-1) + ... + 1`, hence quadratic. Replacing the NFA with a faster DFA without changing the scanning strategy does not by itself remove this repeated work.

## 4. Remember failed continuations

Parse It uses failed-configuration tabulation inspired by Thomas Reps's [Maximal-munch tokenization in linear time](https://research.cs.wisc.edu/wpis/papers/toplas98b.pdf). A configuration is a compiled matcher state paired with an absolute byte offset. A Dense DFA state summarizes the reachable Thompson frontier. The key is scoped to one immutable source session and one compiled matcher.

Suppose a scan has explored all active paths and its last accepting endpoint is `k`. Consider a consuming configuration explored strictly after `k`. It cannot reach a later acceptance on this source. If it could, the exhaustive exploration would have found an accepting endpoint greater than `k`, contradicting the selection.

A later scan reaching the same configuration can therefore omit it without changing the selected rule or endpoint. Absolute offsets matter because a regex assertion can depend on surrounding source characters. Matcher identity matters because a state number from another automaton does not mean the same thing. The implementation records long overrun configurations and avoids creating a table for short bounded tails.

## 5. What complexity is claimed?

For a fixed automaton and a forward tokenization, successful token prefixes are disjoint except for boundaries. A long failed continuation can be expanded before it is recorded, then later visits can be suppressed by the table. Short overruns have bounded work per token. Under expected constant-time hash lookup this gives expected linear scanning work in source length, with linear worst-case table space for a fixed automaton. Constants depend on the automaton.

This is a statement about matcher work under its stated assumptions, not a universal linear-time guarantee for every lexer action or every handwritten lexer. Arbitrary source rewinds, repeated use of different matchers, action execution, sublexer calls and allocation contribute their own cost. An ordered-matching compatibility mode has a different selector.

## 6. Why keep a reference behavior?

Dense DFA, its embedded form, and Thompson NFA select the same rule ID and endpoint. Dense transitions report an endpoint one transition later, so the scan observes the transition on the following byte or the special EOF transition. At a match state it chooses the first accepting declaration. The bounded builder falls back to Thompson for unsupported assertions such as Unicode word boundaries. The embedded image is validated and selected for the target byte order.

Tests compare endpoints and source spans, enumerate prefix matches, isolate matcher identities, and bound the work on the adversarial input. Match observations record the farthest byte read, including lookahead and EOF. An observation is reusable across a source edit only when its dependency ends at or before the first replaced byte. The ordered regex selector conservatively depends on the whole source. Lexer actions produce the token values again when the new buffer requests them.

The implementation relies on `regex-automata` for automaton construction; the selection loop and failure table implement the grammar's lexer policy. The present evidence is a scoped complexity argument plus differential tests, not a formal verification of the entire regex dependency. See [Examples and validation](../guide/validation.md) for measured data and [Lexer grammar reference](../reference/lexer.md) for the user-facing API.

## An endpoint law

Suppose the matched rule at each endpoint is already the earliest accepting
declaration, with `None` for endpoints that accept nothing. A tail with no
accepting endpoint can be ignored without changing the selected rule.

```coq
Fixpoint longest {Rule} (candidates : list (option Rule)) : option Rule :=
  match candidates with
  | [] => None
  | candidate :: rest =>
      match longest rest with Some rule => Some rule | None => candidate end
  end.

Lemma longest_append {Rule} (prefix suffix : list (option Rule)) :
  longest (prefix ++ suffix) =
  match longest suffix with Some rule => Some rule | None => longest prefix end.
Proof.
  induction prefix as [|head rest IH]; simpl.
  - destruct (longest suffix); reflexivity.
  - rewrite IH. destruct (longest suffix); reflexivity.
Qed.

Theorem skip_failed_continuation {Rule} (prefix tail : list (option Rule)) :
  longest tail = None -> longest (prefix ++ tail) = longest prefix.
Proof. intros Failed; now rewrite longest_append, Failed. Qed.
```

This law is about a list of observations. The matcher tests check that its
failed-configuration table supplies the required premise on real inputs.
