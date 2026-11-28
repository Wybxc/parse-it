use parse_it::{lexer::Span, parse_it, ErrorKind, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Block -> Vec<Option<char>> { '{' Statement* '}' => self, }

        pub Statements -> Vec<Option<char>> { Statement* => self, }

        pub Guarded -> Vec<Option<char>> {
            Statement '!' => vec![],
            !Statement Statement* => self,
        }

        pub Alternative -> &'static str {
            Statement => "statement",
            'x' ';' => "another alternative",
        }

        pub Single -> Option<char> { Statement => self, }

        pub Balanced -> Vec<bool> { '[' BalancedStatement* ']' => self, }

        #[recover(until(';'), before(']'), balanced('(', ')'), balanced('[', ']'), with = false)]
        BalancedStatement -> bool {
            'f' '(' 'a' ')' ';' => true,
            'b' ';' => true,
        }

        pub Call -> () { 'f' '(' 'a' Expect<')'> ';' end => (), }

        pub Delete -> () { 'f' Expect<')', delete> ';' => (), }
        pub Replace -> () { 'f' Expect<')', replace> ';' => (), }

        #[recover(using = skip_to_end)]
        pub Custom -> &'static str { 'a' '!' => "valid", }

        fn skip_to_end(input: &mut parse_it::ParseInput<'_>, error: &parse_it::Error)
            -> Result<&'static str, parse_it::Failure>
        {
            assert_eq!(error.span.start, 0);
            while !input.is_empty() {
                input.discard_current()?;
            }
            Ok("repaired")
        }

        #[recover(using = no_progress)]
        pub Stuck -> () { 'a' => (), }

        fn no_progress(_: &mut parse_it::ParseInput<'_>, _: &parse_it::Error)
            -> Result<(), parse_it::Failure> { Ok(()) }

        pub InsertOncePerSite -> () { 'x' Expect<')'> Expect<';'>* '!' end => (), }


        pub LocallyStrict -> &'static str { value:Alternative Terminator => value, }

        #[recover(until(';'), with = ())]
        Terminator -> () { '!' ';' => (), }

        pub Cut -> () {
            'l' ^ ['a' | 'b'] end => (),
            'l' 'c' end => (),
        }

        pub SpeculativeCut -> () {
            &('l' ^ 'a') 'l' 'a' => (),
            'l' 'c' => (),
        }

        #[recover(until(';'), before('}'), with = None)]
        Statement -> Option<char> {
            c:@['a' | 'b'] ';' => Some(c),
            '(' ';' 'a' ')' ';' => Some('a'),
        }

        pub Sum -> usize {
            lhs:Sum '+' rhs:Operand => lhs + rhs,
            Operand => self,
        }

        #[recover(until(';'), with = 0)]
        Operand -> usize { '1' ';' => 1, }
    }

    #[lexer]
    mod lex {
        pub Tokens -> () {
            r"\s+" => continue,
            "a" => (),
            ";" => (),
            "end" => (),
        }
    }

    #[parser]
    mod tokens {
        type Lexer = super::lex::Tokens;

        pub Records -> Vec<bool> { Record* => self, }

        #[recover(until(';', "end"), with = false)]
        Record -> bool { 'a' ';' => true, }
    }
}

#[test]
fn recovery_keeps_later_statements_and_the_enclosing_delimiter() {
    let parser = grammar::Block::default();
    let input = "{a;x;b;y}";
    assert!(parser.parse_complete(input).is_err());

    let report = parser.parse_recovering(input);
    assert_eq!(report.output, Some(vec![Some('a'), None, Some('b'), None]));
    assert_eq!(report.errors.len(), 2);
    assert_eq!(report.errors[0].found(input), Some("x"));
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 3, end: 5 }));
    assert_eq!(report.errors[1].found(input), Some("y"));
    assert_eq!(report.errors[1].skipped(), Some(Span { start: 7, end: 8 }));

    let report = parser.parse_recovering("{}");
    assert_eq!(report.output, Some(Vec::new()));
    assert!(report.errors.is_empty());
}

#[test]
fn recovery_uses_a_synchronizer_after_failure_and_can_finish_at_eof() {
    let parser = grammar::Statements::default();
    let report = parser.parse_recovering("(;x);b;");
    assert_eq!(report.output, Some(vec![None, Some('b')]));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].span, Span { start: 2, end: 3 });
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 0, end: 5 }));

    let report = parser.parse_recovering("a;b");
    assert_eq!(report.output, Some(vec![Some('a'), None]));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].kind(), ErrorKind::UnexpectedEof);
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 2, end: 3 }));
}

#[test]
fn recovery_preserves_strict_alternatives_and_replays_only_committed_errors() {
    let report = grammar::Alternative::default().parse_recovering("x;");
    assert_eq!(report.output, Some("another alternative"));
    assert!(report.errors.is_empty());

    // The first branch recovers a statement, then fails on '!'. The second branch
    // first probes in strict mode and then reuses the recovered memo entry.
    let report = grammar::Guarded::default().parse_recovering("x;b;");
    assert_eq!(report.output, Some(vec![None, Some('b')]));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 0, end: 2 }));
}

#[test]
fn recovery_preserves_errors_already_committed_before_a_fatal_error() {
    let report = grammar::Single::default().parse_recovering("x;?");
    assert_eq!(report.output, None);
    assert_eq!(report.errors.len(), 2);
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 0, end: 2 }));
    assert_eq!(report.errors[1].span, Span { start: 2, end: 3 });
    assert_eq!(report.errors[1].skipped(), None);
}

#[test]
fn recovery_is_kept_once_when_a_left_recursive_seed_grows() {
    let report = grammar::Sum::default().parse_recovering("1;+x;+1;");
    assert_eq!(report.output, Some(2));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 3, end: 5 }));
}

#[test]
fn recovery_skips_unrecognized_characters_and_ignores_trailing_trivia() {
    let input = "a;🙂enda; \n ";
    let report = tokens::Records::default().parse_recovering(input);
    assert_eq!(report.output, Some(vec![true, false, true]));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].kind(), ErrorKind::Lexical);
    assert_eq!(report.errors[0].found(input), Some("🙂"));
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 2, end: 9 }));

    let report = tokens::Records::default().parse_recovering(" \n ");
    assert_eq!(report.output, Some(Vec::new()));
    assert!(report.errors.is_empty());
}

#[test]
fn a_later_error_does_not_let_recovery_replace_a_valid_alternative() {
    let input = "x;?;";
    let report = grammar::LocallyStrict::default().parse_recovering(input);
    assert_eq!(report.output, Some("another alternative"));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].found(input), Some("?"));
}

#[test]
fn cut_preserves_nested_choice_and_is_scoped_to_lookahead() {
    use parse_it::Expected;

    let parser = grammar::Cut::default();
    assert!(parser.parse("lb").is_ok());
    let error = parser.parse("lc").unwrap_err();
    assert_eq!(
        error.expected(),
        &[Expected::Char('a'), Expected::Char('b')]
    );
    assert!(grammar::SpeculativeCut::default().parse("lc").is_ok());
}

#[test]
fn synchronization_respects_nested_and_enclosing_delimiters() {
    let parser = grammar::Balanced::default();
    let input = "[f(?;);b;]";
    let report = parser.parse_recovering(input);
    assert_eq!(report.output, Some(vec![false, true]));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].found(input), Some("?"));
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 1, end: 7 }));

    let report = parser.parse_recovering("[f(?]");
    assert_eq!(report.output, Some(vec![false]));
    assert_eq!(report.errors[0].skipped(), Some(Span { start: 1, end: 4 }));
}

#[test]
fn explicit_expect_inserts_a_missing_terminal_without_consuming_the_next_token() {
    use parse_it::{Expected, Repair};

    let parser = grammar::Call::default();
    assert!(parser.parse("f(a;").is_err());
    assert!(parser.check("f(a;").is_err());
    let report = parser.parse_recovering("f(a;");
    assert_eq!(report.output, Some(()));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(
        report.errors[0].repair(),
        Some(&Repair::Insert {
            at: Span::empty(3),
            expected: Expected::Char(')')
        })
    );
}

#[test]
fn a_zero_width_repair_cannot_repeat_at_the_same_site() {
    let report = grammar::InsertOncePerSite::default().parse_recovering("x!");
    assert_eq!(report.output, Some(()));
    assert_eq!(report.errors.len(), 2);
    assert!(report.errors.iter().all(|error| error.skipped().is_none()));
}

#[test]
fn local_repairs_delete_or_replace_only_in_the_recovery_pass() {
    use parse_it::{Expected, Repair};

    let parser = grammar::Delete::default();
    assert!(parser.parse("fé);").is_err());
    let report = parser.parse_recovering("fé);");
    assert_eq!(report.output, Some(()));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(
        report.errors[0].repair(),
        Some(&Repair::Delete {
            span: Span { start: 1, end: 3 },
        })
    );
    let report = parser.parse_recovering("fé;");
    assert!(report.output.is_none());
    assert!(report.errors[0].repair().is_none());

    let parser = grammar::Replace::default();
    let report = parser.parse_recovering("fé;");
    assert_eq!(report.output, Some(()));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(
        report.errors[0].repair(),
        Some(&Repair::Replace {
            span: Span { start: 1, end: 3 },
            expected: Expected::Char(')'),
        })
    );
    let report = parser.parse_recovering("f");
    assert_eq!(report.errors[0].expected(), &[Expected::Char(')')]);
    assert!(report.errors[0].repair().is_none());
}

#[test]
fn custom_rule_recovery_must_advance_before_publishing_its_repair() {
    use parse_it::Repair;

    let parser = grammar::Custom::default();
    assert_eq!(parser.parse_recovering("a!").output, Some("valid"));
    let report = parser.parse_recovering("é!");
    assert_eq!(report.output, Some("repaired"));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(
        report.errors[0].repair(),
        Some(&Repair::Custom {
            consumed: Span { start: 0, end: 3 },
        })
    );
    let stuck = grammar::Stuck::default().parse_recovering("x");
    assert!(stuck.output.is_none());
    assert_eq!(stuck.errors[0].kind(), ErrorKind::NoProgress);
}
