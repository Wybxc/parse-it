use parse_it::{parse_it, ParseIt, Span, SyntaxReuse, SyntaxSession};

parse_it! {
    #[lexer]
    mod lex {
        pub Tokens -> () {
            r"\s+" => continue,
            r"a*b" => (),
            r"[ax;!]" => (),
        }
    }

    #[lexer]
    #[parse_it(replay_lexer = false)]
    mod disabled {
        pub Tokens -> () { "a" => (), }
    }

    #[lexer]
    mod opaque {
        pub Tokens -> usize { r"[0-9]+" => self.parse().unwrap(), }
    }

    #[parser]
    mod grammar {
        type Lexer = super::lex::Tokens;

        pub Document -> () { Item* => (), }
        Item -> () { ["a" | "b" | "x"] Expect<';'> => (), }

        pub Longest -> () {
            Word* => (),
        }

        Word -> () {
            "aaaaab" => (),
            'a' => (),
            'x' => (),
        }
    }

    #[parser]
    mod characters {
        type Lexer = parse_it::CharLexer;

        pub Document -> () { Item* => (), }
        Item -> () {
            'a' !'b' => (),
            ['a' | 'b' | 'é' | '🐈'] Expect<';'> => (),
            'é' => (),
            '🐈' => (),
        }
    }
}

#[test]
fn automatic_lexer_replay_is_conservative_and_can_be_disabled() {
    fn replayable<L: parse_it::LexIt>(_: L) -> bool {
        L::REPLAYABLE
    }

    assert!(replayable(lex::Tokens));
    assert!(!replayable(disabled::Tokens));
    assert!(!replayable(opaque::Tokens));
}

fn same_tree(updated: &parse_it::SyntaxTree<'_>, fresh: &parse_it::SyntaxTree<'_>) {
    assert_eq!(updated.root(), fresh.root());
    assert_eq!(updated.diagnostics(), fresh.diagnostics());
    assert_eq!(updated.is_complete(), fresh.is_complete());
}

#[test]
fn reuses_lexer_work_and_rule_evaluations_over_several_revisions() {
    let parser = grammar::Document::default();
    let mut session = SyntaxSession::new(parser);
    let first = session.parse("a; a; a; a; a;");
    assert_eq!(session.reuse(), SyntaxReuse::default());
    let next = "a; a; a; a; b;";
    let second = session
        .reparse(&first, next, Span { start: 12, end: 13 })
        .unwrap();
    same_tree(&second, &parser.parse_syntax(next));
    assert!(session.reuse().lexer_matches >= 5, "{:?}", session.reuse());
    assert!(session.reuse().parser_rules >= 2, "{:?}", session.reuse());

    let next = "a; a; a; a; b";
    let third = session
        .reparse(&second, next, Span { start: 13, end: 14 })
        .unwrap();
    same_tree(&third, &parser.parse_syntax(next));
    assert_eq!(third.diagnostics().len(), 1);
    assert!(session.reuse().parser_rules >= 2, "{:?}", session.reuse());

    let different = parser.parse_syntax(next);
    let last = session
        .reparse(&different, "a; a; a; a; b;", Span::empty(13))
        .unwrap();
    same_tree(&last, &parser.parse_syntax(last.source()));
    assert_eq!(session.reuse(), SyntaxReuse::default());
}

#[test]
fn invalidates_lexer_decisions_that_read_beyond_their_consumed_token() {
    let parser = grammar::Longest::default();
    let mut session = SyntaxSession::new(parser);
    let old = session.parse("xaaaaax");
    let source = "xaaaaab";
    let changed = session
        .reparse(&old, source, Span { start: 6, end: 7 })
        .unwrap();
    same_tree(&changed, &parser.parse_syntax(source));
    assert!(changed.is_complete());
    assert_eq!(changed.dependency().consumed.end.get(), 2);
    assert_eq!(session.reuse().parser_rules, 1);
    assert_eq!(session.reuse().lexer_matches, 1);
}

#[test]
fn edited_syntax_matches_a_fresh_pass_of_valid_and_damaged_documents() {
    let parser = grammar::Document::default();
    let mut session = SyntaxSession::new(parser);
    let mut rng = 17327_u64;
    let mut versions = vec![("a; a; a; a; a; a; a; a;".to_owned(), Span::empty(0))];
    let mut next = || {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        (rng >> 32) as usize
    };
    for iteration in 0..600 {
        let old = &versions.last().unwrap().0;
        let mut boundaries = old
            .char_indices()
            .map(|(offset, _)| offset)
            .collect::<Vec<_>>();
        boundaries.push(old.len());
        let start = next() % boundaries.len();
        let removed = usize::from(next().is_multiple_of(2) && start + 1 < boundaries.len());
        let replaced = Span {
            start: boundaries[start],
            end: boundaries[start + removed],
        };
        let text = if iteration % 29 == 0 {
            "a; a; a; a; a; a;"
        } else {
            ["", "a;", "x", "🐈", "!", "é", "b;"][next() % 7]
        };
        let mut updated = old.clone();
        updated.replace_range(replaced.start..replaced.end, text);
        versions.push((updated, replaced));
    }

    let mut previous = session.parse(&versions[0].0);
    let mut hits = SyntaxReuse::default();
    for (source, replaced) in &versions[1..] {
        let updated = session.reparse(&previous, source, *replaced).unwrap();
        same_tree(&updated, &parser.parse_syntax(source));
        hits.lexer_matches += session.reuse().lexer_matches;
        hits.parser_rules += session.reuse().parser_rules;
        previous = updated;
    }
    assert!(
        hits.lexer_matches > 100 && hits.parser_rules > 20,
        "{hits:?}"
    );
}

#[test]
fn relocates_unchanged_character_rules_after_a_utf8_edit() {
    let parser = characters::Document::default();
    let mut session = SyntaxSession::new(parser);
    let mut previous = session.parse("b;aaaa🐈aaaa");
    for (source, span) in [
        ("éb;aaaa🐈aaaa", Span::empty(0)),
        ("🐈éb;aaaa🐈aaaa", Span::empty(0)),
        ("b;aaaa🐈aaaa", Span { start: 0, end: 6 }),
    ] {
        let tree = session.reparse(&previous, source, span).unwrap();
        let fresh = parser.parse_syntax(source);
        same_tree(&tree, &fresh);
        assert_eq!(tree.dependency(), fresh.dependency());
        assert!(
            session.reuse().parser_rules >= 8,
            "{source}: {:?}",
            session.reuse()
        );
        previous = tree;
    }
}

#[test]
fn moved_nodes_share_relative_storage_and_rebase_each_observation() {
    use parse_it::{GreenNode, SyntaxElement, SyntaxTree};

    fn last_item<'a>(tree: &'a SyntaxTree<'_>) -> &'a GreenNode {
        let SyntaxElement::Node(document) = &tree.root().children()[0] else {
            panic!("document node")
        };
        let Some(SyntaxElement::Node(item)) = document.children().last() else {
            panic!("item node")
        };
        item
    }
    fn token(node: &GreenNode) -> &parse_it::SyntaxToken {
        let SyntaxElement::Token(token) = &node.children()[0] else {
            panic!("matched token")
        };
        token
    }

    let parser = characters::Document::default();
    let mut session = SyntaxSession::new(parser);
    let old = session.parse("aaaa🐈é");
    let moved = session.reparse(&old, "🐈aaaa🐈é", Span::empty(0)).unwrap();
    let (before, after) = (last_item(&old), last_item(&moved));
    assert!(before.shares_structure_with(after));
    assert_eq!(
        token(after).span.start,
        token(before).span.start + "🐈".len()
    );
    assert_eq!(
        after.dependency().consumed.start.get(),
        before.dependency().consumed.start.get() + 1
    );
    assert_eq!(old.token_id(token(before)), moved.token_id(token(after)));
    same_tree(&moved, &parser.parse_syntax(moved.source()));
}

#[test]
fn relocated_character_results_match_full_reparsing_through_damaged_edits() {
    let parser = characters::Document::default();
    let mut session = SyntaxSession::new(parser);
    let mut seed = 109314_u64;
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize
    };
    let mut versions = vec![("ab;aaaé🐈aaaa".to_string(), Span::empty(0))];
    for iteration in 0..300 {
        let old = &versions.last().unwrap().0;
        let boundaries = old
            .char_indices()
            .map(|(offset, _)| offset)
            .chain([old.len()])
            .collect::<Vec<_>>();
        let start = random() % boundaries.len();
        let end = (start + random() % 3).min(boundaries.len() - 1);
        let span = Span {
            start: boundaries[start],
            end: boundaries[end],
        };
        let text = if iteration % 19 == 0 {
            "aaéab;🐈b;aaaa"
        } else {
            ["", "a", "b", "é", "🐈", ";", "!", "ab;"][random() % 8]
        };
        let mut updated = old.clone();
        updated.replace_range(span.start..span.end, text);
        versions.push((updated, span));
    }

    let mut previous = session.parse(&versions[0].0);
    let mut reused = 0;
    for (source, span) in &versions[1..] {
        let tree = session.reparse(&previous, source, *span).unwrap();
        let fresh = parser.parse_syntax(source);
        same_tree(&tree, &fresh);
        assert_eq!(tree.dependency(), fresh.dependency(), "{source}");
        reused += session.reuse().parser_rules;
        previous = tree;
    }
    assert!(reused > 0);
}
