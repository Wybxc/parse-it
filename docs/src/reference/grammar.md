# Parser grammar reference

This chapter is a lookup reference for the parser DSL. The examples assume familiarity with [captures](../guide/captures.md), [lexers](../guide/lexing.md), and [rule composition](../guide/composition.md). For the lexer DSL, see [Lexer grammar reference](lexer.md); for Rust methods and result types, see [Runtime API reference](runtime.md).

## Modules and rule declarations

A `parse_it!` invocation contains modules marked `#[parser]` or `#[lexer]`. Inside a parser module, define `type Lexer` and the rules. Rust items such as imports and type declarations can accompany the grammar.

```rust,ignore
#[parser]
mod grammar {
    type Lexer = super::lex::Tokens;
    pub Program -> Ast { Statement* => Ast(self), }
    Statement -> Stmt { /* productions */ }
}
```

A rule has a name and one or more productions. Declare its output type with `-> Type`, or omit it for a [forwarding rule with an inferable output](#parameters-and-templates). `pub` exposes a generated Rust entry type for concrete rules along accessible module paths. Rule names in the grammar namespace are distinct from names used as Rust output types. A production consists of a nonempty grammar expression, an optional predicate, and a Rust action (`=>` or `=>?`). Use `empty` to match an empty expression.

Rule declarations can also have value parameters or template parameters. See the sections below.

## Expression index

| Expression | Matching behavior |
| --- | --- |
| `'a'`, `"word"` | A whole token with the indicated lexeme |
| `Token::Number(n)` | Token matching a Rust pattern |
| `<T>` | Token convertible to `T` via `TryConvert<T>` |
| `Rule` | Call a rule |
| `Rule(args...)` | Call a value-parameterized rule |
| `Template<P, Q>` | Instantiate a grammar template |
| `P Q` | Sequence |
| `(P Q)` | Group |
| `[P \| Q]` | Ordered choice |
| `P?` | Optional match |
| `P*`, `P+` | Zero/one or more matches |
| `P{n}`, `P{m,n}` | Exact or bounded repetitions |
| `&P`, `!P` | Positive/negative lookahead |
| `empty` | Successful empty match |
| `end` | Require end of token stream |
| `^` | Commit the current choice |
| `@P`, `~P`, `name:P` | Keep, erase, or name a capture |
| `Spanned<P>` | Keep a value and its span |
| `Lexeme<P>` | Keep the matched source slice |
| `Expect<literal>` | Require a literal; allow explicit insertion during recovery |

Grouping can be used to make an operand explicit, e.g. `(',' Item)*` or `!('a' 'b')`. A parser string literal is not a regular expression or a sequence of character tokens: it matches one token's whole lexeme.

## Selection and consumption

Ordered choice selects the first successful alternative. A subsequent expression failing does not cause a previously successful inner choice to reconsider its alternatives. For example, `['a' | ('a' 'b')] 'c'` fails on `abc`; `['a' 'c' | 'a' 'b' 'c']` succeeds. Repetition is greedy and does not give back matches to satisfy a following expression.

A positive lookahead succeeds if the operand succeeds; negative lookahead succeeds on ordinary failure. Neither advances the cursor nor returns captured values. Probes run strictly and roll back managed transactions and local syntax events; hard failures are not converted into ordinary negative matches. A cut inside a probe does not commit an enclosing branch.

`^` commits the active choice after the prefix that distinguishes the intended branch. A later failure cannot select a sibling of that committed alternative. Nested choices retain their own boundaries. Use cut to improve local failure handling, not as a substitute for ordinary grammar structure.

## Captures and actions

A successful expression produces an ordered sequence of capture slots. The default shapes are:

| Expression | Shape |
| --- | --- |
| Character/string literal | No slots |
| Rule or typed terminal | One slot |
| Token pattern | Bound variables, in pattern order |
| Lookahead, `empty`, `end`, cut | No slots |
| `Spanned<P>`, `Lexeme<P>` | One slot |

Sequencing concatenates slots. Zero slots materialize as `()`, one slot as its type, several slots as a flat tuple. A Rust tuple returned by a called rule is itself one slot. Anonymous sequence grouping preserves capture order. The capture shape of a choice must be compatible across branches; rustc checks concrete Rust types.

`@P` keeps natural values and enables literal captures in groups and choices. `~P` removes visible slots and keeps the values that matching still needs inside `P`. A named binding packs the expression's materialized value and retains a bare literal when it has no default capture. Named groups, choices and repetitions establish binding boundaries; inner names do not escape choice or repetition. Use `items:(',' Item)*` to name the aggregate. `self` denotes the aggregate of the production. Using both `self` and a named part may require `Copy`.

For an optional capture, the result is `Option` of the operand's materialized value. Repetition produces `Vec` of that value. Silent repetitions do not allocate a result vector. A finite repeat can accept empty matches subject to `ResourceLimits::max_empty_iterations`. An unbounded repeat must advance the token index on success; provable violations are rejected during generation, and other cases retain a runtime progress check.

`P => expr` returns a Rust expression; `P if condition => expr` rejects ordinarily when the predicate is false; `P =>? expr` accepts `Result` and converts its error through `IntoDiagnostic`. A fallible action's error is not ordinary backtracking. Put decisions affecting recognition in explicit predicates, fallible actions, value arguments or managed recognition state. Ordinary actions can be speculated or omitted in recognition mode.

## Locations

`Spanned<P>` returns `parse_it::Spanned<T>` with fields `value` and `span`. `Lexeme<P>` returns `&'src str`. A consuming match covers the source from the first matched token's start to the last matched token's end, including interior trivia but not surrounding skipped trivia. A match with no input events has an empty span at its starting byte boundary. Positions in diagnostics are byte ranges, not Unicode scalar counts.

## Standard grammar patterns

`Separated<Item, Sep>` allows zero items, `Separated1` requires at least one, and `SeparatedTrailing` allows a trailing separator. A separator is silent and is committed with the following item, or on its own when a trailing separator is allowed. The list operation keeps the diagnostic from a failed extension and checks progress before committing an iteration.

`Delimited<Open, P, Close>` and `Terminated<P, End>` expand to sequences with silent delimiters. `ManyUntil<P, End>` expands to `(!End P)* ~End`, with each template argument grouped as a single expression. The probe checks for `End` without repairing or consuming it. The final match consumes it and can use any recovery explicitly declared by `End`. The repetition requires a potentially consuming operand. See [the composition chapter](../guide/composition.md) for examples.

## Parameters and templates

A value-parameterized rule uses `Elements(n: usize) -> Vec<T>`. Calls such as `Elements(length)` can refer to previously named captures. They follow Rust ownership: move or copy a value, borrow with `&value`, or call `.clone()` explicitly. Early destructuring that also retains the entire aggregate can require `Copy`. Use one production to consume a move-only parameter, or pass a shared reference to speculative alternatives. The recognition specialization retains values used in arguments, bounds, and predicates.

A template abstracts over grammar expressions at compile time:

```rust,ignore
List<T; Item: T, Sep: _> -> Vec<T> { /* productions */ }
CommaItems<Item> -> Vec<Item::Output> { /* productions */ }
```

The semicolon separates explicit Rust type parameters from grammar parameters. `_` accepts any capture shape. `List<Word, ','>` infers `T` from the argument where possible. `List<MyWord; Word, ','>` supplies it explicitly. `Item::Output` projects the materialized capture type of the supplied expression. A bare literal contributes no slot. Write `@'x'` or `@"text"` in the argument to capture it.

A grammar parameter substitutes an expression with its original slots. Labels internal to the argument are available to its own matches and dependencies. To name its materialized value in the template, bind the parameter there. A type constraint checks that materialized value and preserves sequence flattening, cut, syntax tracing, and rule depth. A call to a named rule keeps one output slot and its own rule boundary.

Rust in the template resolves in its defining module. Explicit Rust type arguments, typed terminals and runtime bounds written at the call site resolve in the caller's module. When a cross-module argument has captures whose types only rustc can infer, pass a named rule with an explicit result. A template or ordinary rule can omit its result type when every production forwards `self` and the inferred capture shapes agree. Use an explicit type for opaque Rust actions, unknown capture types, or recursive output inference.

Equivalent instantiations are reused before analysis, including recursive references to the same instance. Recursion that keeps expanding template arguments is rejected at the instantiation limit. The compiler uses shared structural keys and reuses projected argument shapes to bound work before lowering.

## Files and namespaces

`include!("grammar/expressions.pit");` splices a fragment relative to the consuming crate root. Included declarations participate in the same analysis; generated `include_str!` tracks file changes. Grammar diagnostics may include fragment location and enclosing rule, while Rust type errors still use expansion sites.

`mod name { ... }` scopes both grammar and Rust declarations. Use `use expressions::{Expr, Atom as Primary};` to import grammar names. `self::` and `super::` address the current or enclosing scope. A path with an accessible rule and an accessible Rust binding of the same name is ambiguous. Give one declaration a distinct name or qualify the Rust binding through its original path. Public rules in public nested modules have Rust entry paths such as `grammar::expression::Expr`. A rule named `Expr` can return a Rust type named `Expr` imported privately within its defining module.

Grammar imports use named bindings, groups and aliases. Put visibility and attributes on the grammar declaration. All resolved rules participate in the same recursion analysis.

`mod expression;` loads `expression.pit` or `expression/mod.pit` from the enclosing grammar directory. An inline parser root starts at the consuming crate's `src/` directory. A file at `name.pit` gives its children the `name/` directory, and children of `name/mod.pit` use that same directory. The outer `#[parser] mod name;` form also searches `src/`.

Use `#[path = "grammar/expression.pit"]` for a crate-root-relative override. Loaded grammar files are tracked as compiler dependencies. A nested declaration without a matching `.pit` file can still be an ordinary Rust module. Use explicit `.rs` paths when a Rust module needs disambiguation.

Use `extern parser Name -> Value = path::function;` for a handwritten parser accepting `&mut ParseInput<'src, Lexer>` and returning `Result<Value, Failure>`. The callback path and optional output annotation resolve in the declaring module. An unsuccessful speculative match rolls back input with the branch. `#[consumes_input]` asserts progress and is checked at runtime. External functions may delegate to compatible compiled parsers in another crate. Source-level sharing can use a `macro_rules!` wrapper around the combined DSL.

## Left recursion

Direct and mutual left recursion are supported, including after nullable prefixes. Left-recursive cycles through lookahead are rejected. A simple direct prefix followed by a required terminal suffix can be lowered to a loop when the recursive alternatives precede seeds and other restrictions are met (ordinary construction actions, no recursive suffix call to the rule, no incompatible run-time dependencies). This permits move-only ASTs for typical expression chains.

General left-recursive components use typed seed growth, including directly recursive rules that need a singleton component. At an entry position a component reevaluates requested members in declaration order. The first success becomes a seed, including an empty success. A strictly longer match replaces it; equal-width matches keep the earlier result. Commitment or hard failure can end growth. Intermediate seeds belong to the active invocation; completed cache entries distinguish relevant conditions, including depth. During recovery, strict probes may extend an active recovery seed without additional repairs. Eager seed growth uses cloneable outputs and can execute actions repeatedly.

Experimental in 0.4, `#[parse_it(defer_actions = true)]` opts eligible rules into typed construction plans. Actions opted into this mode must tolerate delayed construction. The runtime may choose an eager strategy for ineligible rules. With the same action contract, `#[parse_it(defer_actions = "auto")]` selects eligible seed-growing recursion with potentially costly output and the calls required to build that output. Small scalar outputs, cheap tuples and shared references use eager growth unless a selected rule requires their plans. Ordinary construction is eager by default, and loop-lowered rules use their direct loops. Supported output captures include literals, bindings, grouped and ordered alternatives, optional and repeated captures, the standard list operations, `Lexeme`, `Spanned`, and calls to other eligible rules. Matching uses the same cursor operations, including lookahead, cut and inline `Expect` repairs.

References from arguments, bounds and named predicates demand immediate values. The final action can delay other captures. A capture needed by both phases keeps its usual eager evaluation. A parameter or read-only context may guide recognition, while an action that reads it keeps the eager path. The same fallback applies to captured typed terminals without a reusable plan, aggregate predicates, fallible or recognition actions, rule-level recovery, and loop-lowered rules. Modules with mutable environments or debugging enabled use the ordinary path. A shared plan constructs owned values separately for each selected occurrence. See [Demand and selected derivations](../semantics/derivation.md).

Mixing left and right recursion can be surprising. The first maximal derivation determines the result (e.g. `Expr '^' Expr` with a base `'a'` groups `a^a^a` as `a^(a^a)` for this style of grammar). Prefer explicit precedence levels. See [recursive expressions](../guide/expressions.md) and [parser semantics](../semantics/parser.md).

## Diagnostics and recovery

`#[label("identifier")]` supplies an initial mismatch label. After the rule consumes input, later expectations remain specific. For public diagnostic types, see the [runtime reference](runtime.md).

| Recovery construct | Contract |
| --- | --- |
| `Expect<')'>` | Insert a missing literal when recovering |
| `Expect<')', delete>` | Remove one unexpected token if the next matches |
| `Expect<')', replace>` | Substitute for one present token |
| `#[recover(until(';'), with = fallback)]` | Skip to and consume a synchronizer at or after the error; return fallback |
| `before('}')` | Leave an enclosing synchronizer for the caller |
| `balanced('(', ')')` | Track delimiter nesting during synchronization |
| `#[recover(using = repair)]` | Call a custom recovery function that consumes at least one event on success |

Synchronization occurs after the rule's allowed alternatives fail. Synchronizers are whole-token character or nonempty string lexemes. Use at least `until` or `before` in a synchronization annotation; `with` produces the rule's output. Recovery prefers a matching strict alternative and may extend an explicitly recoverable repetition in that alternative. It is a local strategy rather than a global edit search. Insertions are limited per site and token position and by the session budget. Repairs that cannot make acceptable progress fail. Resource failures and unrecoverable lexing errors cannot be synchronized away.

## Environments and execution modes

The optional grammar aliases `type Context`, `type State`, and `type RecognitionState` expose `context`, `state`, and `recognition` respectively. Context is fixed per invocation. Construction state is for ordinary construction and recovery actions; recognition state may affect later matches. Managed mutations follow the selected transaction policy. See [Context, parameters, and state](../guide/context-state.md) and the [runtime reference](runtime.md).

Generated `check` and the initial strict syntax pass omit construction-only actions. Computations required by recognition remain. The recovering syntax pass can evaluate typed actions. Within an invocation, ordinary value caches can reuse safe mismatches, and recognition caches may reuse successful positions, diagnostics, and syntax events. Memo hits preserve tracked reads and depth-limit behavior. The optimizer excludes opaque effects and disables automatic memoization in mutable environments. [Syntax sessions](../guide/syntax-edits.md) can also replay eligible strict rule results on the unchanged prefix after an edit.

## Static analysis and configuration

The compiler checks rule references, productive base cases, supported recursion, provably invalid unbounded repetition and other structural conditions. It computes productivity, nullability and effect summaries. Disjoint required literal heads can dispatch directly. Unknown progress cases remain checked at runtime.

Configure advisory grammar lints (`shadowed_alternative`, `unused_rule`, `unused_capture`) using `#[allow(...)]`, `#[warn(...)]` or `#[deny(...)]` on modules or rules. An unused private rule is diagnosed when the module has public entries and none reaches the rule. `#[parse_it(lints = "deny")]` makes the corresponding advisory default strict; `"allow"` suppresses warnings. Invalid grammar structure remains an error. `#[parse_it(optimize = false)]` disables automatic literal dispatch, memoization and syntax rule replay for comparison. The separate `defer_actions` option still applies. See [Examples and validation](../guide/validation.md) for the tests.
