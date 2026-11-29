# Effects and execution modes

The pure model in [Parser and capture semantics](parser.md) describes a parser by its successful end position or ordinary failure. That model is useful for studying choice and sequence, but it cannot describe a parser that updates a symbol table, produces diagnostics, or reads a language option.

This chapter explains what the richer runtime observes and why those observations matter to optimization.

## 1. Speculation introduces an effect problem

Consider two productions that share a prefix:

```rust,ignore
Program -> char {
    ch:Record '!' => ch,
    ch:Record '?' => ch,
}
```

Suppose `Record` appends its matched letter to a vector. On `a?`, the first production may append `a` and then fail at `!`. The second production succeeds. If we merely reset the input cursor after failure, the vector contains two copies of `a` although the selected parse has one record.

A parser that reads and writes external state needs to specify more than a cursor. Backtracking should restore the parts of the state that are meant to be speculative. In Parse It this is done with an explicit transaction policy, not by trying to undo arbitrary Rust code.

## 2. Transactions compose with choices

A managed state supports `checkpoint`, `rollback` and `commit`. A speculative branch opens a checkpoint. If the branch loses, rollback restores the checkpoint. If it wins, commit incorporates its changes into the enclosing transaction. The outer transaction must still be able to roll back the committed inner branch.

```text
outer checkpoint
    inner checkpoint
        state change
    commit inner
    another match fails
rollback outer         # both inner and later changes are undone
```

A complete parse publishes its managed effects only after the end check succeeds. A prefix or stream parse commits the accepted rule. Check and syntax entries roll back their entry transaction according to the state policy. `SimpleState` intentionally does not roll back; it is suitable for an interner allowed to retain unused entries, not for a symbol table requiring exact undo.

The input buffer is shared across forks. Reading another token can extend that buffer even if a branch fails, but only the selected branch advances the committed parser position. A lexer is expected to produce its token sequence independently of parser backtracking.

## 3. Distinguish dependencies from output construction

The grammar has several ways to depend on additional values. Their separation is useful for both the API and the compiler.

| Mechanism | Semantic role |
| --- | --- |
| `Context` | Read-only information fixed for the entry invocation |
| Value parameter | Read a value supplied for this call, possibly derived from prior input |
| `State` | Managed output-construction effects |
| `RecognitionState` | Managed state whose changes can influence future recognition |
| Failure | Determines which alternatives may be tried |
| Repair | Explicitly accepts a damaged input region and records a diagnostic |

The first two are reminiscent of Reader and dependent sequencing: an expression can depend on an environment or a value from a preceding expression. The last two state mechanisms are not interchangeable. An interner may only change how we represent a recognized identifier. A typedef environment may determine whether a later token sequence is a declaration at all.

An arbitrary Rust function may perform effects that the compiler cannot see. An action not mentioning `state` is not necessarily pure. The supported semantic model depends on the explicit environment interfaces and documented contracts for ordinary actions; it does not promise to roll back global mutation, I/O, panics or arbitrary interior mutation.

## 4. Failure is control flow; a diagnostic is evidence

Ordinary mismatch asks a choice to try its next alternative. A committed failure records that a cut has already selected an alternative. Fatal failures (including lexical, semantic or resource failures) do not participate in ordinary backtracking. A diagnostic describes where and why a failure occurred; it is not itself the complete control-flow decision.

For instance, `if predicate` is a soft grammar condition, while `=>?` handles a Rust `Result` whose error means that a matched value cannot be constructed or validated. Ordinary optional and repetition do not erase hard failures. Explicit recovery may handle eligible lexical or semantic errors, but not exhausted resource limits or unrecoverable lexical failures.

Diagnostics accumulated in speculative branches must be distinguished from committed repairs. The runtime records useful farthest-failure hints and selected repair effects. A probe uses a strict attempt, rolls back managed state, does not consume tokens, discards local syntax events and does not propagate local cut commitment to the caller. Hard failures can still escape it.

## 5. One grammar, several observations

A generated entry may build a Rust value, recognize the complete input, or record a syntax tree. The grammar supplies the same matching structure to all three modes.

In value mode, construction actions supply the result. In recognition mode, a value used only to construct the final AST can be omitted. But a value needed by a predicate, dependent repetition bound, or call argument must be computed. A predicate using `self` demands the aggregate value. A fallible action must still run where it determines success. Recognition-state changes also matter even when the final value is unused.

Consider these two actions:

```rust,ignore
Number -> u64 { Token::Number(text) =>? text.parse::<u64>(), }
Expression -> Expr { Number => Expr::Number(self), }
```

The conversion may overflow, so `check` cannot simply discard it. The final enum constructor may be omitted when nothing else depends on its result. A syntax entry traces strict recognition first; typed actions may be necessary in a recovery pass to construct placeholders or call a custom repair function.

The intended agreement of strict `parse` and `check` is recognition agreement under the action and environment contracts. It is not a promise that they execute every Rust function the same number of times. User-visible effects outside the contracts can invalidate such an equivalence.

## 6. Effect summaries and caching

A memo table reuses the result of an earlier computation. That is valid only if the key and replay data distinguish everything relevant to that computation.

For a pure rule the token position and invocation conditions may suffice. A context-dependent rule can also depend on its environment or arguments. Replaying a successful recognition-state mutation would require replaying its effects, not just moving the cursor. Even in a pure parser, a depth limit or tracked lookahead range can be observable.

The code generator propagates separate effect sets for value and recognition modes through the rule graph. It distinguishes opaque Rust, context, construction state, recognition state, user failure, dependent operations, cut and repair. These are conservative syntactic summaries; they do not prove the purity of arbitrary Rust. A literal value argument may permit caching when its called rule is otherwise eligible. When recognition needs a captured value, the summary includes the effects of computing that value along the ordinary path.

Within an invocation, ordinary value mode can reuse safe strict mismatches. Recognition mode can reuse successful end positions with diagnostic hints, inspected extents and syntax events when tracing. A mutable environment disables automatic rule memoization.

`SyntaxSession` keeps a separate cache across revisions. It can replay a successful strict rule result if the rule's recognition effects qualify and all events it depended on are still valid. The dependency includes speculative reads and any farther reads by the lexer. The [incremental chapter](incremental.md) describes prefix reuse and suffix relocation for character events.

## 7. Recursive growth and repair

A general left-recursive group cannot commit each intermediate result as if it were final. The compiler identifies rules that may call one another before consuming an event. An active invocation records requested members and grows their typed seeds. A singleton grows through the same driver with its candidate inlined and no member demand vector. A first success, even at zero width, initializes the seed. Only a success consuming more tokens replaces it; committed or fatal failure can seal a member. Final entries distinguish relevant invocation conditions such as depth.

Recovery makes the choice of candidate particularly important. A strict probe during a recovery growth round may use an active recovery seed without performing another repair. Without this distinction, a repair in an earlier alternative could replace a perfectly valid derivation because some unrelated later token was damaged. The interaction tests cover that case and nullable seed growth through a committed insertion.

Eager seed growth uses cloneable outputs, and general seed growth rejects mutable environments. For common direct left-recursive expression forms, loop lowering moves the accumulating AST. In the opt-in derivation fragment, the cache keeps a shared construction plan and the value phase executes selected plans via an explicit stack.

Use `#[parse_it(defer_actions = true)]` or `#[parse_it(defer_actions = "auto")]` when ordinary construction actions can be delayed and their discarded executions carry no meaning. The compiler follows [capture demand](derivation.md) to keep dependencies available for recognition. A module with a mutable environment or debugging enabled keeps eager construction. A read-only context may still guide a predicate, and a predicate that needs a deferred operand materializes it immediately.

## 8. Evidence and limits

Tests cover rollback through both kinds of lookahead, failed complete entries, nested transaction policies, committed recovery in recursive components, memo transparency under depth limits, and syntax tracing across overlapping forks. The independent recognition model covers a smaller fragment; the Rust integration tests exercise richer behavior.

The [memoization chapter](memoization.md) proves transparency for a pure model when a cached observation equals the result on the same input. Transactional state, recovery and Rust actions are covered by the operational contracts and integration tests above. See [Examples and validation](../guide/validation.md) for reproduction commands.
