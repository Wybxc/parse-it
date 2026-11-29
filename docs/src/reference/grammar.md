# Grammar semantics

## Recognition and values

A successful expression may advance the token index and produces zero or more
ordered capture slots. A single slot materializes as its Rust value. Multiple
slots materialize as a flat tuple. A tuple returned by a called rule occupies
one slot.

| Expression | Default capture |
| --- | --- |
| Character or string literal | None |
| Rule call or typed terminal | One value |
| Token pattern | Its bound variables in pattern order |
| Lookahead, cut, `empty`, or `end` | None |
| `Spanned<P>` or `Lexeme<P>` | One value |

`@P` keeps natural values and enables literals inside a group or choice.
`~P` discards all its slots. `name:P` binds the expression's materialized
value and keeps a bare literal when it has no natural capture. Named
groups, choices and repetitions materialize their own values. Names
inside a choice or repetition stay inside that expression. An outer
binding such as `items:(',' Item)*` names the aggregate result.

The action's `self` is the aggregate of all capture slots. Use a named
capture for individual slots. If an action consumes both `self` and a
named slot, that slot must be `Copy`.

Anonymous sequence grouping preserves capture order. Ordered choice
selects the first matching branch. Reordering branches or distributing a
following sequence over them can change which input is accepted. Rust
checks the concrete types of corresponding choice slots.

## Repetition

`P?` materializes captured values as `Option`. `P*`, `P+`, `P{n}` and
`P{m,n}` produce a `Vec` of each iteration's materialized value. Silent
repetition counts iterations without allocating a vector. Finite repetition
can match zero-width expressions. A successful unbounded iteration must
advance a token index.

## Semantic actions and spans

`P if condition => expr` backtracks when the predicate returns false.
`P =>? expr` converts a Rust `Result` using `IntoDiagnostic`. A semantic
error propagates through normal alternatives, optional expressions, and
repetition. An explicit recovery rule may handle it. Lexers also support
`=>?` for fallible token construction.

`Spanned<P>` returns `Spanned { value, span }`. `Lexeme<P>` returns a
borrowed slice of the original source. For consuming matches the span starts
at the first token and ends at the last, including any intervening trivia.
A match with no input events has an empty span at its starting byte boundary.

Semantic actions participate in speculative parsing. Keep their effect on
recognition confined to explicit predicates and fallible actions.

## Checking and recursive expressions

Use `ParseIt::check` to recognize a full input without constructing its AST.
The generated specialization omits ordinary actions when the value they
produce does not participate in a later recognition operation. Predicates
and fallible actions still run where required.

A direct left-recursive prefix with required terminal suffixes can be
evaluated as a loop. Recursive alternatives must all precede the seeds.
Their own actions must be ordinary constructions. Each suffix starts with
a terminal and cannot call the current rule directly. The compiler keeps
suffix choices in source order and moves the accumulator into an action
only after matching its entire suffix. This preserves recognition and
semantic values for ordinary actions whose results depend on their inputs.
General direct and mutual left recursion use typed seed growth. The compiler
groups rules that can call each other before consuming a token. At each entry
position the group reevaluates requested members in declaration order. The
first success creates a seed, including a zero-width success. Later successes
replace it only after consuming strictly more tokens. Equal-width results
retain the earlier value. A committed or fatal failure ends growth for that
member. Intermediate seeds are confined to the active group invocation, and
only its final entry result is memoized. Completed entries include the calling
rule depth so a memo hit observes the same depth limit as a fresh evaluation.
In a recovering parse, each candidate still prefers a matching strict
alternative. A strict choice probe in the current growth round can extend an
active recovery seed without performing additional repairs. Cycles through
lookahead are rejected.

Seed-growing actions and external parsers can run multiple times. Use
side-effect-free code and cloneable output for these rules. The compiler
rejects seed-growing rules with mutable parser environments. For grammars
combining left and right recursion, the first maximal derivation determines
the output. For example, `Expr '^' Expr | 'a'` groups `a^a^a` as `a^(a^a)`.
Separate precedence levels to specify different grouping. The bounded growth approach draws
on [Warth et al.](https://tinlizzie.org/~awarth/papers/pepm08.pdf),
[Medeiros et al.](https://arxiv.org/abs/1207.0443), and
[Tratt's analysis](https://tratt.net/laurie/research/pubs/html/tratt__direct_left_recursive_parsing_expression_grammars/).

## Diagnostics

Put `#[label("identifier")]` on a rule to describe an initial mismatch using
the grammar's terminology. After the rule consumes a token, errors report the
expectations at the later position. `Error::diagnostic()` exposes the
classification, expectations, byte span, annotations and repair.
`Diagnostic::render(source)` shows the first affected line.
`SourceLocation::at(source, offset)` reports one-based line and Unicode scalar
column numbers for valid byte positions.

## Explicit recovery

`Expect<')'>` matches the closing token in strict mode. In a recovering
parse it can record a synthetic insertion without consuming the next token.
A recovery site can insert at most once per token position, and the session
also has an insertion limit. Repetition treats such an insertion as
progress only when it actually changes the selected repair history.

Use `balanced('(', ')')` inside `#[recover(...)]` to skip over nested pairs
while looking for a synchronizer. The scanner leaves an enclosing
`before(...)` token for the caller. `Expect<')', delete>` removes one
unexpected input token when the following token matches. `Expect<')', replace>`
accepts a substitute for one present token. These sites retain their strict
matching behavior during ordinary parsing.

Use `#[recover(using = repair_statement)]` to pass the failed rule's input
and diagnostic to a handwritten recovery function. The function returns the
same output type as the rule and must consume at least one token on success.
`ParserState::discard_current` advances over one token or recoverable lexical
error. `Error::repair` exposes the applied operation and its source range.

## Compose rules

Use `Separated<Item, Sep>` for a list that may be empty,
`Separated1<Item, Sep>` for a nonempty list, and
`SeparatedTrailing<Item, Sep>` when a trailing separator is allowed.
Each form keeps the items and discards separators. `Delimited<Open, P, Close>`
and `Terminated<P, End>` keep the inner value. `ManyUntil<P, End>`
collects items until it recognizes and consumes the ending expression.

Put `include!("grammar/expressions.pit");` in a parser module to splice in
rules and Rust items from a file relative to the crate root. Included files
participate in the same analysis. Cargo tracks edits to them through a
generated `include_str!` dependency.

Declare a handwritten rule with
`extern parser Name -> Value = path::to::function;`. The function receives
a mutable `ParseInput<'src, Lexer>` and returns `Result<Value, Failure>`.
An external failure rolls back the token position with the rest of the
branch. Attach `#[consumes_input]` to assert that a successful call
consumes an input event. A rule without a visibility modifier lives in the
grammar namespace and can use the same name as its Rust output type.

A fragment's grammar diagnostics can identify its file and enclosing rule
declaration. Rust type errors still use the expansion site. Include paths
are relative to the consuming crate.

For compiled rules shared across crates, pass a function path to
`extern parser`. The function takes the same lexer-specific session as the
caller. It can delegate to a compatible `ParseIt::parse_stream` entry and
convert the error to a `Failure`. For source-level sharing, a library can
export a `macro_rules!` wrapper that accepts additional DSL tokens and invokes
`parse_it!` on the combined grammar. Both sets of rules then participate in
the same static analysis.

### Grammar namespaces

Nested `mod` blocks scope grammar rules and Rust declarations. Name grammar
rules with `use child::Rule`, `use super::other::Rule`, or an alias such
as `use child::Rule as Item`. Import groups can contain both grammar and
Rust names. Parse It resolves grammar declarations and rustc resolves Rust
types and expressions. An ambiguous path can use explicit `import` for the
grammar or a Rust-qualified path for the Rust binding.

A public rule in a public nested module is callable from Rust. For example,
`grammar::expression::Expr::default().parse(source)` calls the same
production that an enclosing grammar can import. In `Expr -> Expr`,
the first name declares a rule and the second names its Rust result type.
A private Rust import can have the same spelling as the local parser entry.
Visibility on an entry and its containing modules controls its Rust path.

The original `grammar` and `import` syntax stays available for fragment
namespaces and existing grammars. File fragments keep the scope of their include.

### Value parameters

Declare `Elements(n: usize) -> Vec<Value>` to bind a value during a rule
invocation. An invocation can read an earlier named capture. For example,
`length:Length ':' items:Elements(length)` passes a prefix to a rule whose
body can repeat `Value{n}`. A simple named capture owns its value. Pass
`Rule(value)` to move or copy it according to its Rust type, `Rule(&value)`
to borrow it, and `Rule(value.clone())` for an explicit clone. Values are
available to subsequent actions as long as Rust allows the requested use.

Use a single production for a rule that consumes a move-only argument.
Speculative alternatives can share a borrowed argument. Destructuring a
named capture early while retaining its whole value in `self` still uses
`Copy`. The check specialization keeps values read by bounds, arguments,
predicates, and other recognition operations.

### Entry points

Public rules support strict complete parsing, prefix parsing, stream
parsing, checking, recovery, and syntax trees. Ordinary rules expose the
methods through `ParseIt`. Parameterized rules take their arguments after
the source or stream. Managed rules use the corresponding `_with_context`,
`_with_state`, `_with_recognition`, or `_with` methods. Start a managed
stream with `session_with_state` or the corresponding environment suffix.
The stream holds the state borrow until it is dropped.

Recovery and syntax entries may need arguments for a second pass. They
accept cloneable arguments directly. Use `replay_argument(|| make_value())`
to supply each attempt with a fresh move-only value. For a single strict
syntax pass with an existing value, use `parse_syntax_once`. The shared
`parse_it::parser::ParseEntry` protocol exposes these operations to code that already has a
lexer session and a tuple of arguments.

### Compile-time templates

A declaration such as `List<T; Item: T, Sep: _> -> Vec<T>` has a Rust
type parameter and two grammar parameters. `List<Word, ','>` infers
`T` from the type declared by `Word`. You can also write
`List<MyWord; Word, ','>` to pass the type explicitly. `_` permits a
grammar parameter with any capture shape.

Template calls instantiate ordinary grammar rules before analysis. Instances
with the same type and grammar arguments are reused, including recursive
calls to the same instance. An expanding recursive template is diagnosed
when it reaches the instantiation limit.

For a template that only needs a rule's output type, write
`CommaItems<Item> -> Vec<Item::Output>` and use `Item` like any other
grammar parameter. A rule that forwards `self` in every alternative can omit
its return type when the capture shape is known, as in
`Wrapped<Open, Item, Close> { ~Open Item ~Close => self, }`. Add an explicit
result type for recursive inference, unknown capture types, and arbitrary
Rust construction actions. Across modules, wrap grammar arguments containing
local Rust code in named rules to preserve their Rust scope.

## Context and state

Declare a grammar module's `type Context` to expose a read-only `context`
in Rust arguments, bounds, predicates and actions. Invoke the entry rule via
`parse_with_context(source, &options)` or `check_with_context`.

Declare `type State` for construction state and use `state` in ordinary
actions. The value must implement `TransactionalState`. The standard
policies are `CloneState`, append-only `TruncateState`, `JournalState`
for explicit undo, and `DeferredState` for outermost-commit effects.
`SimpleState` deliberately retains speculative changes.

Use `type RecognitionState` and `recognition` when the state can affect
later matches, such as typedef names in C. This state implements
`RecognitionState` and has a snapshot identity. The compiler avoids
value caches in grammars with mutable state. Construction state is
reserved for ordinary construction and recovery actions.

The corresponding entry points are `parse_with_state`,
`parse_with_recognition`, and the equivalent `check_with_…` and
`parse_recovering_with_…` forms. When more than one capability is
configured, use `parse_with`, `check_with` or `parse_recovering_with`,
passing the declared capabilities in context, construction state,
recognition state order. Successful complete parses commit the selected
effects. Failed complete parses roll them back. Checking preserves changes
needed during recognition and rolls back its session when it finishes.

## Static analysis and automatic optimization

The compiler computes rule facts for productivity, zero-width matches and
separate effects in value and recognition modes. It rejects unbounded repetition when it can prove the
operand succeeds at end of input without consuming a token. Unknown cases
keep the runtime progress check. Finite repetition permits consecutive empty
matches up to `ResourceLimits::max_empty_iterations`.

Alternatives with distinct required literal heads can dispatch directly on
the first token. The generated recognizer preserves the grammar's choice
order, cuts and expected tokens. Repeated calls without opaque effects can
reuse a strict mismatch at the same input position and rule depth. Failure
tables never hold output values. Recognition tables can also replay a
successful cursor, diagnostic hints, and syntax events when tracing. Each entrypoint creates its own
tables for the supplied context. Mutable environments keep this automatic
caching disabled. Set `#[parse_it(optimize = false)]` to disable automatic
dispatch and memoization.

The grammar lints `shadowed_alternative`, `unused_rule`, and `unused_capture`
can be configured with `#[allow(...)]`, `#[warn(...)]`, or `#[deny(...)]` on
the module or rule. An unused private rule is diagnosed when the module
defines public entries and none can reach that rule. On lexer modules,
`unreachable_lexer_rule` detects a pattern already matched by an earlier
rule in the same lexer.

## Lossless syntax trees

Call `ParseIt::parse_syntax(source)` to build an immutable tree of successful
rule invocations. The tree preserves matched and virtual lexer tokens,
trivia, discarded text, and tokens synthesized by recovery. If parsing
cannot finish, it retains the unparsed tail and its terminal diagnostic.
Original text can be reconstructed by concatenating the leaves' source
slices. Inserted leaves have empty spans.

Generated entries trace strict recognition for the initial syntax pass.
Operations needed by recognition still run. The recovery pass evaluates
typed fallbacks and custom repairs. Managed syntax methods roll back
transactional state changes when the tree is returned. Retrying entries
obtain fresh arguments for each pass. A single strict pass accepts
already-owned arguments.

The tree and its rule nodes report consumed and inspected event ranges.
Lookahead, unsuccessful alternatives, and EOF checks can extend the inspected
range. Use [syntax edits](../guide/syntax-edits.md) to preserve token identities
and share unchanged prefix nodes across source versions.
