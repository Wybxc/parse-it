# Updating a syntax tree after an edit

An editor rarely receives a complete, valid source file only once. Users insert characters, delete tokens, and temporarily leave expressions unfinished. A parser for an editor should preserve source text and useful references across such changes.

Lossless syntax trees are supported in 0.4. `SyntaxSession` is experimental. Its observable tree and diagnostics follow fresh parsing under the documented lexer contract. How much of an earlier computation it reuses depends on the grammar and the edit.

## What a syntax tree keeps

`parse_syntax` returns a lossless concrete syntax tree rather than the AST constructed by ordinary semantic actions. Successful rule invocations form nodes. Leaves describe tokens, skipped trivia, virtual tokens, discarded text, and synthetic repair tokens. Diagnostics explain errors. Even if parsing cannot finish, the tree retains the unparsed tail.

An AST may represent `(1 + 2)` simply as an addition. A CST keeps enough information to reconstruct parentheses and spaces as well. Inserted repair tokens have empty source spans; they must not be confused with original characters.

Nodes are immutable. Each tree exposes the byte spans and token indices of its own source. A `CharLexer` syntax session can share the relative structure of an unchanged rule even when its position moves.

## Why identity is different from position

If you insert a space before a word, its byte offset changes even if the word itself remains the same. An editor may want to keep a reference to that word. `SyntaxTokenId` represents a stable identity for a nonempty, matched source token, independent of its current position. Use the token in the **new** tree to retrieve its new span or event index.

An update is described by the new source and the range of bytes replaced in the old source. An insertion uses an empty span, a deletion replaces a nonempty span with no text, and a replacement may change the source length. The range must align with UTF-8 boundaries and accurately describe the change.

## Apply an edit

Use the same parser and settings for the old and new source. In the following example, the character `é` occupies two UTF-8 bytes. The string `éa` is three bytes long, so an empty span at byte 3 inserts `b` at the end.

```rust
use parse_it::{parse_it, ParseIt, Span, SyntaxElement};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Document -> () { Word+ => (), }
        Word -> () { ['é' | 'a' | 'b'] => (), }
    }
}

let parser = grammar::Document::default();
let before = parser.parse_syntax("éa");
let after = before.reparse_with("éab", Span::empty(3), |source| {
    parser.parse_syntax(source)
}).unwrap();
assert!(after.is_complete());

let first = |tree: &parse_it::SyntaxTree<'_>| {
    let SyntaxElement::Node(document) = &tree.root().children()[0] else { panic!() };
    let SyntaxElement::Node(word) = &document.children()[0] else { panic!() };
    let SyntaxElement::Token(token) = &word.children()[0] else { panic!() };
    tree.token_id(token)
};
assert_eq!(first(&before), first(&after));
```

`reparse_with` validates the edit and checks that the supplied parser returned a tree for the new source. If you use a managed grammar, provide the same grammar settings and an appropriate environment in the closure. The syntax entry follows the configured transaction policy. `SimpleState` deliberately keeps speculative changes.

Matching, nonempty source leaves may retain their ID in either unchanged prefix or shifted suffix. Skipped, virtual, and inserted leaves do not have a stable source-token ID. The result includes fresh diagnostics, source spans and dependency ranges.

## A node may read beyond its own text

Imagine a rule `Word -> () { 'a' !'b' => (), }` that accepts `a` only when the following character is not `b`. On input `ac`, the rule consumes the `a` but also inspects the `c`. Changing `c` to `b` invalidates the result even though the consumed `a` is untouched.

For this reason the tree tracks both **consumed** and **inspected** event ranges. Failed alternatives, probes, and EOF checks may extend the inspected range. The update may reuse an identical prefix node only when its absolute layout and its consumed and inspected events are stable. A changed probe can prevent reuse of a node whose text did not change.

## Reuse lexer selections and strict rule results

`SyntaxTree::reparse_with` builds a fresh tree through its callback and then shares eligible syntax nodes. For repeated edits with an ordinary `ParseIt` entry, `SyntaxSession` can also skip matcher transitions and reuse successful strict rule results in unchanged regions.

```rust
use parse_it::{parse_it, ParseIt, Span, SyntaxSession};

parse_it! {
    #[lexer]
    mod lex {
        pub Tokens -> () {
            r"\s+" => continue,
            r"[ab;]" => (),
        }
    }

    #[parser]
    mod grammar {
        type Lexer = super::lex::Tokens;
        pub Document -> () { Item* => (), }
        Item -> () { ['a' | 'b'] Expect<';'> => (), }
    }
}

fn main() {
    let parser = grammar::Document::default();
    let mut session = SyntaxSession::new(parser);
    let before = session.parse("a; a; a; a; a;");

    let source = "a; a; a; a; b;";
    let after = session.reparse(&before, source, Span { start: 12, end: 13 }).unwrap();
    let fresh = parser.parse_syntax(source);
    assert_eq!(after.root(), fresh.root());
    assert_eq!(after.diagnostics(), fresh.diagnostics());
    assert!(after.is_complete());
    assert!(session.reuse().lexer_matches > 0);
    assert!(session.reuse().parser_rules > 0);
}
```

Start a history with `session.parse(source)`, then pass each returned tree to the next `reparse` call. A tree from another history starts fresh evaluation. `reuse()` reports lexer selections and rule evaluations saved during the latest update. These counts are separate from token IDs and shared green nodes.

The compiler selects rules whose strict recognition results can be replayed. `CharLexer` supports replay by default. The generated lexer above qualifies automatically because it only skips trivia and emits unit tokens. More general actions may opt in when they reproduce the same events and effects on the same prefix. Lexer actions run again when the buffer needs their token values. See the [lexer reference](../reference/lexer.md#replay-across-source-edits) for the contract.

An edit invalidates computations that started before the edit and read
into or across it, even when their consumed text is unchanged. With
`CharLexer`, each Unicode scalar forms one event. A certified rule in the
unchanged suffix can keep its relative tree and acquire a new position.
`GreenNode::shares_structure_with` detects shared storage even when the
public positions differ. Reading `children()` exposes spans and event
indices in the current source. Matching suffix leaves can retain their
token IDs independently of computation reuse.

Generated regex lexers and ordinary handwritten lexers use prefix replay
because an earlier edit can change their suffix boundaries. Recovery
uses the ordinary evaluation path.

For the underlying ideas, see [Incremental Packrat Parsing](https://ohmjs.org/pubs/sle2017/incremental-packrat-parsing.pdf) and [Fast Incremental PEG Parsing](https://people.seas.harvard.edu/~chong/abstracts/YedidiaC2021.html).
