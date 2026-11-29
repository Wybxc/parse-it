use std::sync::Arc;

use parse_it::{
    parse_it, GreenNode, ParseIt, Span, SyntaxEditError, SyntaxElement, SyntaxToken,
    SyntaxTokenKind,
};

fn overlapping_fork(input: &mut parse_it::ParseInput<'_>) -> Result<(), parse_it::Failure> {
    let mut fork = input.fork();
    fork.parse_char('é')?;
    fork.parse_char('b')?;
    input.parse_char('é')?;
    input.advance_to(&fork);
    Ok(())
}

parse_it! {
    #[lexer]
    mod lexer {
        pub Tokens -> () {
            r"\s+|//[^\n]*" => continue,
            r"\p{Alphabetic}+" => (),
            r"[();!?]" => (),
        }
    }

    #[parser]
    mod external {
        type Lexer = parse_it::CharLexer;
        extern parser Overlap -> () = super::overlapping_fork;
        pub Entry -> () { Overlap => (), }
    }

    #[parser]
    mod seeded {
        type Lexer = parse_it::CharLexer;

        pub Chain -> usize {
            empty lhs:Chain 'a' => lhs + 1,
            empty => 0,
        }
    }

    #[parser]
    mod grammar {
        type Lexer = super::lexer::Tokens;

        pub Program -> () { 'f' '(' Item Expect<')'> ';' => (), }
        pub Speculation -> () {
            Lost '!' => (),
            Item ';' => (),
        }
        pub Probe -> () { &(Item ';' Item) Item => (), }
        pub Document -> () { Piece* => (), }
        pub ObservedDocument -> () { Observed ';' Item ';' => (), }

        #[recover(until(';'), with = ())]
        Piece -> () { Item ';' => (), }
        Observed -> () { &('x' ';' Item) 'x' => (), }

        Item -> () { ['x' | 'y' | 'é'] => (), }
        Lost -> () { Item => (), }
    }
}

fn leaves<'a>(
    node: &'a GreenNode,
    tokens: &mut Vec<&'a SyntaxToken>,
    rules: &mut Vec<&'static str>,
    errors: &mut usize,
) {
    rules.push(node.kind());
    for child in node.children() {
        match child {
            SyntaxElement::Node(node) => leaves(node, tokens, rules, errors),
            SyntaxElement::Token(token) => tokens.push(token),
            SyntaxElement::Error(_) => *errors += 1,
        }
    }
}

#[test]
fn tree_preserves_unicode_trivia_original_text_and_virtual_repairs() {
    let source = "  // call\n f(é;  ";
    let tree = grammar::Program::default().parse_syntax(source);
    assert!(tree.is_complete());
    assert_eq!(tree.diagnostics().len(), 1);
    let mut tokens = Vec::new();
    let mut rules = Vec::new();
    let mut errors = 0;
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(rules, ["<source>", "Program", "Item"]);
    assert_eq!(errors, 1);
    assert_eq!(
        tokens
            .iter()
            .map(|token| &source[token.span.start..token.span.end])
            .collect::<String>(),
        source
    );
    assert!(tokens
        .iter()
        .any(|token| token.kind == SyntaxTokenKind::Trivia));
    assert_eq!(
        tokens
            .iter()
            .filter(|token| matches!(token.kind, SyntaxTokenKind::Inserted(_)))
            .count(),
        1
    );
    assert_eq!(tree.dependency().consumed.end.get(), 4);
    assert_eq!(tree.dependency().inspected.end.get(), 5);
}

#[test]
fn speculative_nodes_rollback_but_inspected_event_dependencies_remain() {
    let tree = grammar::Speculation::default().parse_syntax("é ;");
    assert!(tree.is_complete());
    assert!(tree.diagnostics().is_empty());
    let mut tokens = Vec::new();
    let mut rules = Vec::new();
    let mut errors = 0;
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(rules, ["<source>", "Speculation", "Item"]);
    assert_eq!(
        tokens
            .iter()
            .filter(|token| token.kind == SyntaxTokenKind::Matched)
            .count(),
        2
    );

    let source = "x;y?";
    let tree = grammar::Probe::default().parse_syntax(source);
    assert!(!tree.is_complete());
    assert_eq!(tree.dependency().consumed.end.get(), 1);
    assert_eq!(tree.dependency().inspected.end.get(), 3);
    let SyntaxElement::Node(probe) = &tree.root().children()[0] else {
        panic!("expected the recognized prefix rule");
    };
    assert_eq!(probe.kind(), "Probe");
    assert_eq!(probe.dependency().consumed.end.get(), 1);
    assert_eq!(probe.dependency().inspected.end.get(), 3);
    tokens.clear();
    rules.clear();
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(errors, 1);
    assert_eq!(
        tokens
            .iter()
            .map(|token| &source[token.span.start..token.span.end])
            .collect::<String>(),
        source
    );
    assert_eq!(tokens.last().unwrap().kind, SyntaxTokenKind::Unparsed);
}

#[test]
fn seed_replay_preserves_rule_events_and_inspection_ranges() {
    let tree = seeded::Chain::default().parse_syntax("aaa");
    assert!(tree.is_complete());
    let mut tokens = Vec::new();
    let mut rules = Vec::new();
    let mut errors = 0;
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(rules, ["<source>", "Chain", "Chain", "Chain", "Chain"]);
    assert_eq!(tokens.len(), 3);
    let SyntaxElement::Node(chain) = &tree.root().children()[0] else {
        panic!("expected a chain");
    };
    assert_eq!(chain.dependency().consumed.end.get(), 3);
    assert_eq!(chain.dependency().inspected.end.get(), 4);
}

#[test]
fn advancing_a_handwritten_parser_over_an_overlapping_fork_keeps_each_byte_once() {
    let source = "éb";
    let tree = external::Entry::default().parse_syntax(source);
    assert!(tree.is_complete());
    let mut tokens = Vec::new();
    leaves(tree.root(), &mut tokens, &mut Vec::new(), &mut 0);
    assert_eq!(
        tokens
            .iter()
            .map(|token| &source[token.span.start..token.span.end])
            .collect::<String>(),
        source
    );
}

#[test]
fn syntax_edit_reuses_prefix_nodes_and_carries_shifted_token_identities() {
    let parser = grammar::Document::default();
    let old = parser.parse_syntax("x;é;y;");
    let source = "x;é;x;y;";
    let updated = old
        .reparse_with(source, Span::empty(5), |source| parser.parse_syntax(source))
        .unwrap();
    let fresh = parser.parse_syntax(source);
    assert_eq!(updated.root(), fresh.root());
    assert_eq!(updated.diagnostics(), fresh.diagnostics());
    assert_eq!(updated.is_complete(), fresh.is_complete());

    let [SyntaxElement::Node(old_program)] = old.root().children() else {
        panic!("expected the original document");
    };
    let [SyntaxElement::Node(new_program)] = updated.root().children() else {
        panic!("expected the updated document");
    };
    for (old, new) in old_program
        .children()
        .iter()
        .zip(new_program.children())
        .take(2)
    {
        let (SyntaxElement::Node(old), SyntaxElement::Node(new)) = (old, new) else {
            panic!("expected piece nodes");
        };
        assert!(Arc::ptr_eq(old, new));
    }

    let mut old_tokens = Vec::new();
    let mut new_tokens = Vec::new();
    leaves(old.root(), &mut old_tokens, &mut Vec::new(), &mut 0);
    leaves(updated.root(), &mut new_tokens, &mut Vec::new(), &mut 0);
    assert_eq!(old.token_id(old_tokens[4]), updated.token_id(new_tokens[6]));
    assert_ne!(old_tokens[4].index, new_tokens[6].index);
    assert_ne!(old.token_id(old_tokens[0]), updated.token_id(new_tokens[4]));

    let removed = updated
        .reparse_with(old.source(), Span { start: 5, end: 7 }, |source| {
            parser.parse_syntax(source)
        })
        .unwrap();
    let mut restored_tokens = Vec::new();
    leaves(
        removed.root(),
        &mut restored_tokens,
        &mut Vec::new(),
        &mut 0,
    );
    assert_eq!(
        old.token_id(old_tokens[4]),
        removed.token_id(restored_tokens[4])
    );
    assert_eq!(old.root(), removed.root());
}

#[test]
fn an_edit_invalidates_nodes_that_inspected_the_change_and_checks_utf8() {
    let parser = grammar::ObservedDocument::default();
    let old = parser.parse_syntax("x;y;");
    let replaced = Span { start: 2, end: 3 };
    let updated = old
        .reparse_with("x;é;", replaced, |source| parser.parse_syntax(source))
        .unwrap();
    let observed = |tree: &parse_it::SyntaxTree<'_>| {
        let [SyntaxElement::Node(document)] = tree.root().children() else {
            panic!("expected an observed document");
        };
        let SyntaxElement::Node(observed) = &document.children()[0] else {
            panic!("expected a lookahead rule");
        };
        observed.clone()
    };
    assert_eq!(observed(&old), observed(&updated));
    assert!(!Arc::ptr_eq(&observed(&old), &observed(&updated)));
    assert_eq!(
        updated
            .reparse_with("x;y;", Span::empty(3), |_| panic!(
                "invalid edit must not parse"
            ))
            .unwrap_err(),
        SyntaxEditError::InvalidEdit
    );
    assert_eq!(
        old.reparse_with("x;é;", replaced, |_| parser.parse_syntax("x;y;"))
            .unwrap_err(),
        SyntaxEditError::SourceMismatch
    );
}
