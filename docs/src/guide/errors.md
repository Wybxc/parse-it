# Reporting and recovering from errors

A useful parser must explain invalid input, not merely reject it. A compiler also often wants to report several errors in one run, and an editor needs a tree even while a user is typing incomplete code.

Start with strict parsing. Add recovery only at points where you understand how to resume.

## Understand a strict failure

The first parser's `parse` returns a `Result`. On failure, inspect the `Error`:

```rust,ignore
match parser.parse(source) {
    Ok(value) => println!("{value:?}"),
    Err(error) => eprintln!("{}", error.diagnostic().render(source)),
}
```

An error has a UTF-8 byte range `span`. `kind()` distinguishes unexpected tokens, unexpected EOF, lexical errors, semantic errors, predicates, resource limits, and other failures. `expected()` gives the available expectations at the farthest ordinary failure; `found(source)` retrieves unexpected source text when applicable. `SourceLocation::at(source, offset)` converts a valid byte position to a one-based line and Unicode scalar column. `Diagnostic::render` provides a simple source-oriented display.

An `#[label("identifier")]` annotation can give an initial mismatch a domain-specific name. Once that rule consumes input, later failures retain their more specific expectations.

## Choose the right kind of failure

A production that does not match is not necessarily a user error. It may simply be the wrong alternative. An `if` predicate returning false is an ordinary rejection; another alternative can still match. A fallible action `=>?` is different: the input has matched the grammar structure, but the conversion or validation failed. For example, converting a string of digits to `u64` may overflow. The error is propagated normally instead of quietly trying an unrelated production. `IntoDiagnostic` is the conversion interface for action errors.

Lexer errors likewise propagate through ordinary choice, optional, and repetition. Explicit recovery can handle a recoverable lexical or semantic failure. Resource exhaustion, no-progress failures, and unrecoverable lexical errors end the entry without a repair retry.

## Commit a distinctive alternative

A statement starting with `let` is probably a declaration in a small programming language. Once that keyword has matched, trying a completely unrelated statement alternative may make the eventual error confusing. Put `^` after the distinguishing prefix:

```rust,ignore
Statement -> Stmt {
    "let" ^ name:Identifier '=' value:Expression ';' => Stmt::Let { name, value },
    Expression ';' => Stmt::Expr(self),
}
```

Cut commits the current choice. If the declaration fails after the cut, the parser does not backtrack into the expression-statement alternative. Choices nested within the declaration still have their own alternatives. Lookahead runs a strict probe and does not commit an enclosing alternative. Place cuts only after a prefix truly distinguishes the grammar case.

## Recover a missing closing token

`Expect<P>` for a literal character or string matches strictly in `parse`. When recovery is enabled, it can record an insertion instead of consuming an unrelated token. A missing semicolon is a simple example:

```rust
use parse_it::{parse_it, ParseIt, Repair};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Statement -> char { @'a' Expect<';'> => self, }
    }
}
let parser = grammar::Statement::default();
assert!(parser.parse("a").is_err());
let report = parser.parse_recovering("a");
assert_eq!(report.output, Some('a'));
assert_eq!(report.errors.len(), 1);
assert!(matches!(report.errors[0].repair(), Some(Repair::Insert { .. })));
```

The report contains a recovered output and a diagnostic. That does not mean the input was valid. The inserted semicolon is synthetic and has an empty source span. `Expect<')', delete>` removes one unexpected token when the following token matches; `Expect<')', replace>` substitutes one present token. All three require the literal in strict parsing.

## Resume at the next statement

When an entire statement is damaged, inserting a token may be insufficient. A synchronization strategy discards a region and resumes at a known boundary. Supply a placeholder of the rule's output type:

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub List -> Vec<Option<char>> { Item* => self, }
        #[recover(until(';'), with = None)]
        Item -> Option<char> {
            'a' ';' => Some('a'),
            'b' ';' => Some('b'),
        }
    }
}
let report = grammar::List::default().parse_recovering("a;?;b;");
assert_eq!(report.output, Some(vec![Some('a'), None, Some('b')]));
assert_eq!(report.errors.len(), 1);
```

`until(';')` consumes the synchronizing token; `before('}')` leaves that token for an enclosing block. Both match whole token lexemes. If nested delimiters matter, add `balanced('(', ')')` (and other pairs as needed). An advanced custom recovery function can be specified with `#[recover(using = repair_statement)]`; it receives the failed rule's input and diagnostic and must consume an event on success.

The recovery pass tries to preserve matching strict alternatives. Repairs are local, not a guarantee of a globally smallest edit. Insertion sites and the session have progress limits to prevent endless repairs. A recovery report has `output: None` if parsing still cannot finish; its errors include committed repairs and the terminal failure.

## Design a useful recovery policy

Use an explicit error node in an AST if downstream processing needs to know that a subexpression was missing. Prefer narrow insertion sites when the intended delimiter is clear, synchronization for a damaged statement, and cut only at a discriminating prefix. Test valid programs as well as malformed ones: recovery should never change a successful strict parse.

A recovering parser may retry actions, and rejected branches may execute actions speculatively. Keep actions pure where possible, or use the managed state policies described in [the previous chapter](context-state.md).

Next: [Choosing a parsing entry point](entrypoints.md).
