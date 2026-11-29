# Updating a syntax tree after an edit

An editor rarely receives a complete, valid source file only once. Users insert characters, delete tokens, and temporarily leave expressions unfinished. A parser for an editor should preserve source text and useful references across such changes.

## What a syntax tree keeps

`parse_syntax` returns a lossless concrete syntax tree rather than the AST constructed by ordinary semantic actions. Successful rule invocations form nodes. Leaves describe tokens, skipped trivia, virtual tokens, discarded text, and synthetic repair tokens. Diagnostics explain errors. Even if parsing cannot finish, the tree retains the unparsed tail.

An AST may represent `(1 + 2)` simply as an addition. A CST keeps enough information to reconstruct parentheses and spaces as well. Inserted repair tokens have empty source spans; they must not be confused with original characters.

The runtime uses immutable, shareable green nodes. This permits an old tree and a new tree to refer to the same node when its information is unchanged. The current representation still includes absolute byte spans and token indices.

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

## What is incremental today?

At revision `7f06543`, the new tree comes from a full syntax pass. The edit API then preserves stable source-token identities and shares qualifying unchanged prefix nodes. This is useful for editor references and structural comparisons. It does **not** yet skip the parser or lexer work for unchanged regions, and it does not promise faster end-to-end parsing than a fresh pass.

True incremental evaluation requires a lexer snapshot and a dependency contract covering lexer lookahead, along with position-independent memo entries and safe replay of relevant semantic effects. For background, see [Incremental Packrat Parsing](https://ohmjs.org/pubs/sle2017/incremental-packrat-parsing.pdf) and [subsequent incremental PEG work](https://people.seas.harvard.edu/~chong/abstracts/YedidiaC2021.html).
