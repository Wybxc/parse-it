# Updating a syntax tree after an edit

Use `SyntaxTree::reparse_with` to apply a single UTF-8 byte-range replacement.
Pass the new source, the range in the old source, and the same syntax parser
and settings. This works with managed entries as well as ordinary parsers.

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

The new tree comes from a full syntax pass. It retains the result of that
pass, including repairs, byte spans, and speculative-read dependencies.
Matching, nonempty source leaves retain an ID when their span moves with the
untouched suffix or stays in the untouched prefix. Use each new leaf for
its current span or event index. Skipped, virtual, and inserted leaves have
no stable source-token ID.

Immutable green nodes already contain absolute token indexes and source
spans. The current update reuses identical nodes in the unchanged prefix
when both their consumed and inspected events are stable. A changed
lookahead can invalidate a node whose consumed text is untouched. This
makes it possible to preserve editor references or compare parts of two
trees by pointer identity.

Incremental evaluation of a rule requires a lexer snapshot and an input
dependency contract strong enough to include matcher lookahead. Stateful
lexing and semantic effects need their own replay contracts. The
incremental PEG literature uses inspected intervals and position-independent
memo entries as a basis for this work. [Dubroy and Warth](https://ohmjs.org/pubs/sle2017/incremental-packrat-parsing.pdf), [Yedidia and Chong](https://people.seas.harvard.edu/~chong/abstracts/YedidiaC2021.html)
