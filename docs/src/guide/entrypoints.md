# Choosing a parsing entry point

A grammar describes one language, but different applications need different results. A compiler needs an AST; a validator needs only acceptance; an editor needs the structure of incomplete source. Parse It generates several entry points so you do not have to maintain separate grammars.

## Pick the result you need

| Method | Use it for | Result |
| --- | --- | --- |
| `parse(source)` | Validate a complete input and build the value | `Result<Output, Error>` |
| `check(source)` | Check a complete input without constructing unnecessary values | `Result<(), Error>` |
| `parse_prefix(source)` | Match the beginning and report the consumed bytes | `Result<Prefix<Output>, Error>` |
| `parse_stream(&mut state)` | Read one rule from an existing session | `Result<Output, Error>` |
| `parse_recovering(source)` | Complete parsing with explicit repairs | `ParseReport<Output>` |
| `parse_syntax(source)` | Keep source structure, trivia and errors | `SyntaxTree` |
| `parse_syntax_once(source)` | Build a tree in one strict pass | `SyntaxTree` |

`parse_complete` is an alias for ordinary `parse`. For generated ordinary rules, import `ParseIt` to call its methods. The `check` specialization skips ordinary actions that merely construct values, but it must keep any computations that affect recognition. Handwritten implementations may use the trait's default `check`, which constructs and discards the result.

## Parse more than one item from a session

Use `ParserState` when your program controls the stream. Unlike independent calls to `parse_prefix`, the calls share the same buffered lexer input and its position.

```rust
use parse_it::{parse_it, CharLexer, ParseIt, ParserState};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Word -> char { @['a' | 'b'] => self, }
    }
}
let parser = grammar::Word::default();
let mut session = ParserState::<CharLexer>::new("ab");
assert_eq!(parser.parse_stream(&mut session).unwrap(), 'a');
assert_eq!(parser.parse_stream(&mut session).unwrap(), 'b');
assert!(session.is_empty());
```

A lexer event position is distinct from a byte offset. For example, a virtual indentation token may consume no bytes but still advance the stream. Complete parsing checks the token stream, accepting trailing trivia skipped by the lexer.

## Parameters and environments

A public parameterized rule accepts its arguments after the source or stream: `parser.parse(source, count)`. A managed rule uses the method suffix corresponding to its environment: `parse_with_context`, `parse_with_state`, `parse_with_recognition`, or `parse_with` for combinations. Environment arguments come before rule arguments. The equivalent check, prefix, recovery, and syntax methods follow the same convention.

A managed stream begins with `session_with_state(source, &mut state)` or the corresponding suffix and borrows the environment until the session is dropped. Use `parse_stream_with_state` to advance it. Each accepted stream call commits its effects; a failed call rolls back under a transactional policy. A complete entry additionally checks EOF before committing.

If a recovery or syntax method may need to retry a move-only argument, pass `replay_argument(|| make_value())`. Cloneable arguments can be supplied directly. A single strict `parse_syntax_once` takes its argument without requiring replay. The [development migration guide](development-migration.md) gives a runnable example.

## AST versus concrete syntax tree

The AST in our calculator contains `Add`, `Mul`, and `Number`. Parentheses and spaces may disappear because they are not important to arithmetic. A **concrete syntax tree** (CST) records the rule invocations and source leaves needed to preserve the original text. Comments and spaces, unmatched text, virtual tokens, and inserted tokens can matter to an editor.

```rust,ignore
let tree = parser.parse_syntax(source);
assert_eq!(tree.source(), source);
for diagnostic in tree.diagnostics() {
    eprintln!("{}", diagnostic.render(source));
}
```

`is_complete()` says whether the selected parse reached the end; inspect diagnostics to distinguish a valid tree from a recovered one. Even an incomplete tree retains the original source and its terminal diagnostic. Generated syntax methods use recognition for their initial strict pass and typed actions if a recovery pass is needed.

For edits and stable token identities, continue with [Updating a syntax tree after an edit](syntax-edits.md). For generic libraries and handwritten parsers, see the [runtime API reference](../reference/runtime.md).
