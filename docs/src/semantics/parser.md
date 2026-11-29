# Parser and capture semantics

A pure recognition expression observes an input token sequence and a
position. It either succeeds at an end position or fails. The grammar's
ordered choice selects the first successful alternative. Sequence passes
the successful cursor to the next expression. These are PEG recognition
rules. [Bryan Ford, Parsing Expression Grammars](https://pdos.csail.mit.edu/~baford/packrat/popl04/)

The runtime also observes values, failure control, diagnostics, semantic
effects and syntax events. Two expressions can agree on recognized
positions while disagreeing on any of the other observations. Every
optimization must identify the observations it preserves.

## Recognition laws and counterexamples

Let `1` denote an empty match and `0` a soft failure without effects.
For total, pure recognition without cut or repair:

| Transformation | Recognition observation |
| --- | --- |
| `(pq)r = p(qr)` | Sequence has the same intermediate positions |
| `1p = p1 = p` | Empty recognition preserves the cursor |
| `(p ⊕ q) ⊕ r = p ⊕ (q ⊕ r)` | The same first-success ordering |
| `p ⊕ 0 = 0 ⊕ p = p` | Soft failure allows the other alternative |
| `p ⊕ p = p` | Reevaluation gives the same result |
| `p(q ⊕ r) = pq ⊕ pr` | Each copy of a pure prefix reaches the same position |

Distribution through a choice on the left can change recognition. With
`p` matching `a`, `q` matching `ab` and `r` matching end of input,
`(p ⊕ q)r` rejects `ab`. The left choice already selected `p`.
`pr ⊕ qr` can match the second branch.

A positive probe can test success at the current position. A negative
probe tests ordinary failure. Neither moves the cursor. Both run strictly,
discard transactions and syntax events, and erase local cut commitment.
Fatal failures still propagate. In the pure fragment, sequential tests
form conjunction at a single position. An unbounded repeat greedily
chooses a sequence of advancing matches. An empty success leads to a
progress error. A finite repeat can accept empty results within its
configured limit.

A cut belongs to the current choice. Once cut commits a branch, a later
mismatch cannot select a different alternative. This makes choice
reassociation sensitive to which branch owns the cut.

## Capture operations

Unbound sequencing concatenates an ordered list of Rust capture types.
The empty capture list is the identity. Materialization maps zero slots
to `()`, one slot to its type, and more slots to a flat Rust tuple. A call
produces one slot containing the called rule's result. Named binding can
pack multiple slots into a single named value.

Capture erasure is idempotent and yields an empty list of visible slots.
Recognition still evaluates anything required by a predicate, a fallible
action, a bound, or a value argument. An optional capture wraps its packed
value in `Option`. Repetition wraps the packed value in `Vec`. The type
projection `Output<Item>` follows these shape rules for inferable grammar
arguments. Rust checks the inferred result and action types.

## Evidence

The codegen tests include a Core Grammar value interpreter and an
independent recognition model. The independent model samples nested
choices, sequences, bounds, probes and cuts. It compiles the same DSL
with plain and optimized codegen and compares cursor, output, error and
check observations. The law tests preserve the distribution counterexample
as well as the lawful cases.
