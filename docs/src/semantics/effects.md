# Effects and execution modes

The same grammar can build a Rust value, recognize input, record a syntax
tree, or compute a static summary. These interpretations share token
matches, ordered alternatives, dependent sequencing, and failure control.
They can observe different outputs.

| Effect | Execution contract |
| --- | --- |
| Context | Read-only for the lifetime of an entry invocation |
| Value parameters | Inputs of a call computed from earlier values and normal Rust ownership |
| Construction state | Managed mutation associated with constructing a result |
| Recognition state | Managed mutation that may change what the next branch recognizes |
| Failure | Soft mismatch, committed mismatch, or fatal failure |
| Repair | Explicit recovery action with a bounded progress or insertion policy |

A speculative branch opens a transaction. Accepting it commits into the
enclosing transaction. Abandoning it restores managed state. A complete
entry commits only after its end check. Checking and syntax entrypoints
roll back their entry transaction according to the configured state policy.

The compiler propagates separate value and recognition summaries through
rule calls. It tracks opaque Rust, declared environment slots, user failure,
dependent operations, cut and repair. Opaque Rust stays effectful even
without a reference to an environment slot. A literal value argument is
constant and can participate in strict memoization if the called rule's
effects allow it.

Recognition evaluates the capture values used by a predicate, a later
value argument or a bound. A predicate that refers to `self` demands the
whole aggregate. Syntax construction traces this recognition pass for
valid inputs. A repair pass can need value construction to supply a typed
fallback or a handwritten recovery function.

## Memoization and left recursion

Ordinary emit mode can reuse an effect-free mismatch. Check mode can
reuse success with its end position, diagnostic effects and committed
syntax events if tracing. A cached mismatch carries its inspected extent.
Recovering and strict evaluations are distinct, and correctness-sensitive limits
must behave the same with a memo hit and a fresh evaluation. Effect
summaries govern whether a rule is eligible for automatic caching.

The left-corner graph identifies recursive groups. A growth round only
evaluates members that have been requested so far. The first successful
match is the seed, including an empty match. A later success replaces it
only with greater token progress. An explicit commitment or fatal failure
can seal an entry. Completed results are scoped to their invocation
conditions. A strict choice probe within recovery can extend a current
seed while withholding any additional repairs.

The execution tests check nullable seed growth under a committed repair,
rollback through positive and negative lookahead, memo transparency under
rule depth limits, and lossless syntax when handwritten parsers advance
over overlapping forks. A memo policy preserves token progress,
diagnostics, tracked reads and committed repair effects for the modes
in which it is enabled.
