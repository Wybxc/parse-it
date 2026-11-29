use parse_it::{parse_it, ParseIt, Span, SyntaxReuse, SyntaxSession};

parse_it! {
    #[lexer]
    #[parse_it(replay_lexer = true)]
    mod lex {
        pub Tokens -> () {
            r"\s+" => continue,
            r"a*b" => (),
            r"[ax;!]" => (),
        }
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
