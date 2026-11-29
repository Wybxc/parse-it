use parse_it::{parse_it, CloneState, Expected, ParseIt, Repair};

parse_it! {
    #[parser]
    mod recursive {
        type Lexer = parse_it::CharLexer;

        pub Document -> usize {
            value:Sum ';' Expect<'!'> end => value,
        }

        Sum -> usize {
            lhs:Product '+' 'a' => lhs + 1,
            'a' Expect<')'> => 100,
            'a' => 1,
        }

        Product -> usize {
            lhs:Sum '*' 'a' => lhs * 2,
            'b' => 2,
        }

        pub DirectDocument -> usize { value:Direct ';' Expect<'!'> end => value, }

        #[recover(before(';'), with = 99)]
        Direct -> usize {
            empty lhs:Direct '+' ^ Expect<'a'> => lhs + 1,
            'a' => 1,
        }

        pub Committed -> usize {
            value:Left ';' end => value,
        }

        Left -> usize {
            lhs:Right '+' ^ Expect<'a'> => lhs + 1,
            empty => 0,
        }

        Right -> usize {
            lhs:Left '*' => lhs + 1,
            empty => 0,
        }
    }

    #[parser]
    mod transactional {
        type Lexer = parse_it::CharLexer;
        type RecognitionState = parse_it::CloneState<Vec<char>>;

        pub Positive -> () {
            &Declare Fresh => (),
        }

        pub Negative -> () {
            !(Declare 'z') Fresh => (),
        }

        pub Complete -> () {
            Declare '!' => (),
            &'a' Fresh '?' => (),
        }

        Declare -> () {
            value:@'a' => recognition.push(value),
        }

        Fresh -> () {
            'a' if recognition.is_empty() => (),
        }
    }
}

#[test]
fn unrelated_recovery_preserves_the_strict_seed_of_a_mutually_recursive_rule() {
    let parser = recursive::Document::default();
    for (valid, damaged, value) in [("a;!", "a;", 1), ("a*a+a;!", "a*a+a;", 3)] {
        assert_eq!(parser.parse(valid).unwrap(), value);
        let recovered = parser.parse_recovering(damaged);
        assert_eq!(recovered.output, Some(value), "{damaged:?} {recovered:?}");
        assert_eq!(recovered.errors.len(), 1, "{recovered:?}");
        assert!(matches!(
            recovered.errors[0].repair(),
            Some(Repair::Insert {
                expected: Expected::Char('!'),
                ..
            })
        ));
        let tree = parser.parse_syntax(damaged);
        assert!(tree.is_complete(), "{tree:?}");
        assert_eq!(tree.diagnostics(), &[recovered.errors[0].diagnostic()]);
    }
}

#[test]
fn mutual_nullable_seed_grows_through_a_committed_repair() {
    let parser = recursive::Committed::default();
    assert_eq!(parser.parse("*+a;").unwrap(), 2);
    assert!(parser.check("*+;").is_err());
    let recovered = parser.parse_recovering("*+;");
    assert_eq!(recovered.output, Some(2), "{recovered:?}");
    assert_eq!(recovered.errors.len(), 1, "{recovered:?}");
    assert!(matches!(
        recovered.errors[0].repair(),
        Some(Repair::Insert {
            expected: Expected::Char('a'),
            ..
        })
    ));
}

#[test]
fn a_singleton_component_replays_inline_and_rule_recovery() {
    let parser = recursive::DirectDocument::default();
    assert_eq!(parser.parse("a+a;!").unwrap(), 2);
    assert_eq!(parser.parse_recovering("a+a;!").output, Some(2));
    for (damaged, expected) in [("a+;!", 2), ("x;!", 99)] {
        assert!(parser.check(damaged).is_err());
        let recovered = parser.parse_recovering(damaged);
        assert_eq!(recovered.output, Some(expected), "{recovered:?}");
        assert_eq!(recovered.errors.len(), 1);
        let syntax = parser.parse_syntax(damaged);
        assert!(syntax.is_complete());
        assert_eq!(syntax.diagnostics(), &[recovered.errors[0].diagnostic()]);
    }
}

#[test]
fn recognition_state_rolls_back_across_both_probes_and_failed_entries() {
    let mut state = CloneState::default();
    for source in ["a", "a!"] {
        let positive = transactional::Positive::default();
        let negative = transactional::Negative::default();
        assert_eq!(
            positive.check_with_recognition(source, &mut state).is_ok(),
            source == "a"
        );
        assert_eq!(
            negative.check_with_recognition(source, &mut state).is_ok(),
            source == "a"
        );
        assert_eq!(
            positive.parse_with_recognition(source, &mut state).is_ok(),
            source == "a"
        );
        assert_eq!(
            negative.parse_with_recognition(source, &mut state).is_ok(),
            source == "a"
        );
        assert!(state.is_empty());
    }
    let parser = transactional::Complete::default();
    parser.parse_with_recognition("a?", &mut state).unwrap();
    assert!(state.is_empty(), "the first branch lost");
    assert!(parser
        .parse_with_recognition("a!extra", &mut state)
        .is_err());
    assert!(
        state.is_empty(),
        "the rule matched but the complete input failed"
    );
    parser.check_with_recognition("a!", &mut state).unwrap();
    assert!(state.is_empty(), "check rolls back the accepted production");
    assert!(parser
        .parse_syntax_with_recognition("a!", &mut state)
        .is_complete());
    assert!(
        state.is_empty(),
        "a syntax tree does not publish recognition state"
    );
    parser.parse_with_recognition("a!", &mut state).unwrap();
    assert_eq!(state.as_slice(), &['a']);
}
