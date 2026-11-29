# Parser and capture semantics

The tutorial showed how a few grammar expressions can describe a language. This chapter asks a different question: when may two such expressions be considered equivalent? The answer is important to a parser generator. If we replace one expression by another to make execution cheaper, we must know what behavior the replacement preserves.

We begin with a deliberately small, pure fragment. Values, failures with different control behavior, and recovery are introduced only after the basic model is clear.

## 1. Recognition as a partial transformation

Fix a finite token sequence `s` of length `n`. A position `i` is a number from zero through `n`, denoting the next event to read. A terminating pure grammar expression `p` denotes a function

```text
R[p](s, i) : Success(j) | Mismatch
```

where a successful `j` satisfies `i <= j <= n`. A mismatch returns no committed cursor. We use a token index rather than a byte offset because virtual tokens can be zero bytes wide. This model leaves out diagnostics, resource limits, lexer errors, semantic values and effects. It is not yet the full runtime.

For a terminal `a`, `R[a](s,i)` succeeds at `i+1` if the next token matches `a`; otherwise it fails. The expression `empty` succeeds at `i`. The expression `end` succeeds at `i` exactly when `i=n`. These primitives allow us to define more complex grammar expressions without talking about generated Rust code.

## 2. Sequence and ordered choice

Write `pq` for sequence. First evaluate `p` at `i`. If it succeeds at `j`, evaluate `q` at `j`; the result is that of `q`. If `p` fails, the sequence fails.

Write `p ⊕ q` for ordered choice. Evaluate `p` at `i`. If it succeeds, use that result. Otherwise evaluate `q` at the *original* position `i`. Unlike nondeterministic union of languages, this choice has a priority order.

For example, let `p` match one `a`, and let `q` match the character sequence `ab`. On input `ab`, `p ⊕ q` succeeds at position 1, not position 2. A later `end` fails. Reversing the alternatives changes the successful end position. A parser therefore denotes more than a set of strings it accepts: its prefix consumption is also observable.

We say two pure expressions are recognition-equivalent if, on every input and starting position, they have the same result (including the end position).

## 3. Algebraic laws and a counterexample

Let `1` denote empty success and `0` denote ordinary failure. For total, deterministic, pure recognition without cut, repair or resource errors, the following equations hold up to recognition equivalence:

| Equation | Reason |
| --- | --- |
| `(pq)r = p(qr)` | The same three computations run at the same successive positions. |
| `1p = p1 = p` | Empty success leaves the position unchanged. |
| `0p = p0 = 0` | A sequence with a failing component cannot succeed. |
| `(p ⊕ q) ⊕ r = p ⊕ (q ⊕ r)` | Both select the first successful expression in the same order. |
| `0 ⊕ p = p ⊕ 0 = p` | An effect-free failure contributes no successful branch. |
| `p ⊕ p = p` | Repeating a deterministic pure attempt cannot change the result. |
| `p(q ⊕ r) = pq ⊕ pr` | Repeating the same pure prefix reaches the same position. |

The last equation is a distribution law, but the opposite direction is generally false. Take `p = 'a'`, `q = ('a' 'b')`, and `r = end`. On input `ab`:

```text
(p ⊕ q) r                 p r ⊕ q r
p succeeds at 1           p succeeds at 1
r fails at 1              r fails at 1
whole sequence fails       retry q from 0
                           q succeeds at 2
                           r succeeds at 2
```

Once the inner choice has succeeded, it does not reconsider its result because an expression outside that choice fails. Ordinary regular-language union does not have this behavior. Do not apply familiar regular-expression or CFG rewrites indiscriminately to PEGs.

For background, see Bryan Ford's [Parsing Expression Grammars](https://pdos.csail.mit.edu/~baford/packrat/popl04/).

## 4. Tests and repetition

Positive lookahead `&p` succeeds at the original position precisely when `p` succeeds. Negative lookahead `!p` succeeds there precisely when `p` fails ordinarily. In the pure total fragment they behave like predicates on a position. Two sequential positive probes test conjunction. Neither probe consumes input or exposes a captured value.

Greedy repetition `p*` repeatedly uses successful advancing matches and stops at the first ordinary failure. It does not search all possible repetition counts. This matters for an expression such as `'a'* 'a'`: the repeat may consume every `a`, leaving none for the following terminal.

If the body succeeds without advancing, repeating it without a bound would not terminate. Parse It rejects provable cases and reports a runtime progress error in other cases. A finite repetition can count zero-width successes up to its resource limit. These conditions distinguish the runtime repeat operator from the unconstrained Kleene star of a language algebra.

## 5. Values and capture algebra

The recognition model deliberately ignores the returned Rust value. It cannot distinguish the grammar that turns `42` into an integer from one that returns the text `"42"`. To describe construction, give a successful expression an ordered list of typed capture slots.

```text
C ::= [] | [T] | C ++ C
```

The concatenation operation `++` on slot lists is associative and has `[]` as its identity. This is the free monoid of ordered typed slots (before materialization). Sequence uses concatenation rather than blindly constructing nested Rust pairs.

Materialization is a separate operation:

```text
M([])           = ()
M([A])          = A
M([A, B, ...])  = (A, B, ...)
```

This makes punctuation disappear from a capture without removing its recognition requirement. If `Expr` contributes one slot `[E]`, then `'(' Expr ')'` has shape `[] ++ [E] ++ [] = [E]`. A rule call contributes a single slot, even when its Rust output is itself a tuple. Anonymous grouping preserves slot order; a named group can pack multiple slots into one value. Choice requires compatible capture shapes.

Capture erasure `~p` has no visible slots and is idempotent. It is not necessarily computational erasure: an operand's predicate or fallible action may still affect recognition. Repetition of a nonempty shape `C` yields `[Vec<M(C)>]`; optional yields `[Option<M(C)>]`. Repetition and optional of a silent expression remain silent. The capture rules therefore explain both output inference and why silent repeats need no result-vector allocation.

The template projection `Item::Output` denotes the materialized type of an inferable grammar argument. It is resolved by the grammar compiler, with concrete Rust type checking delegated to rustc.

## 6. Beyond the pure fragment

The full runtime can distinguish at least the following observations:

| Observation | What equivalence must preserve |
| --- | --- |
| Recognition | Acceptance and end position |
| Values | Constructed Rust values, under an appropriate equality |
| Failure control | Ordinary, committed, and fatal failure behavior |
| Diagnostics | Expected items, source spans, repairs |
| Effects | Managed state changes and other observable actions |
| Syntax trace | Selected rule events, source leaves, and inspected dependencies |

An optimization must specify which observations it preserves and its assumptions. For instance, duplicating a pure prefix may preserve recognition but duplicate a side effect; collapsing a choice may remove diagnostic information. Cut belongs to an active choice, so choice reassociation can change the choice that owns it. Lookahead discards its local transaction and trace and does not commit an enclosing branch; fatal errors can still propagate. See [Effects and execution modes](effects.md) for these additional operations.

Left recursion is outside the simple structural evaluation above. General recursive components use a specified seed-growth strategy: the first successful derivation creates a seed, and strictly longer successes replace it; equal-width candidates retain the earlier result. Ordered alternatives and commitment matter. Do not equate this operational strategy with arbitrary CFG fixed-point semantics. The [grammar reference](../reference/grammar.md) states the supported restrictions and loop-lowering conditions.

## 7. How the model is tested

The codegen tests include a Core Grammar value interpreter and an independent recognition model. Sampled DSL grammars are compiled as Rust in a downstream crate, then compared with the model and with the unoptimized implementation. The tests exercise sequences, choice, finite and unbounded repeats, lookahead and cuts. There are also tests for specific mutual-recursion derivations.

These tests support the algebraic claims in their respective fragments and help find counterexamples. They are not a machine-checked proof of the complete generator. A useful next step for a proposed law is to state its observational equivalence precisely, prove it in the chosen model, and add a corresponding differential test for the generated implementation.


## Typed judgments and machine-checked laws

A resolved expression has a judgment `Γ; Σ ⊢ p : C ! ε`. `Γ`
contains lexical rule names and grammar parameters. `Σ` describes runtime
arguments and available context. `C` is the ordered capture shape and
`ε` keeps the effects for value and recognition execution. Sequence
concatenates capture shapes and joins effects. Binding packs a sequence into
one slot. Erasure drops visible captures and retains dependencies needed for
recognition. A grammar argument supplies its associated output and remains
in the scope where the argument's Rust code was defined.

The compiler uses these distinctions when it specializes templates, lowers a
literal choice, erases unused construction work, and decides whether a rule
can be memoized, deferred, or replayed after an edit. Opaque Rust code
contributes a conservative effect.

The [Rocq model](https://github.com/Wybxc/parse-it/blob/117a662/proofs/Grammar.v)
machine-checks the capture monoid, capture erasure, typed instantiation,
pure prefix distribution, dispatch on distinct literal heads, valid memo
replay, and skipping a failed longest-match continuation. The model is
small enough to state its conditions directly. Rust differential tests
check the corresponding generated execution paths.
