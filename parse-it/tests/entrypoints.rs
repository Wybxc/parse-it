use std::cell::Cell;

use parse_it::{
    parse_it, replay_argument, CharLexer, ErrorKind, ParseEntry, ParseIt, ParserState,
    ResourceLimits, Span, SyntaxSession, TruncateState,
};

#[derive(Debug, Eq, PartialEq)]
pub struct Owned(usize);

parse_it! {
    #[parser]
    mod arguments {
        use super::Owned;
        type Lexer = parse_it::CharLexer;

        pub Elements(source: usize) -> Vec<char> {
            @'a'{source} Expect<';'> => self,
        }

        pub MoveOnly(name: Owned) -> Owned {
            'x' Expect<'!'> => name,
        }

        pub Borrowed(target: &str) -> usize {
            'x' if !target.is_empty() => target.len(),
        }
    }

    #[parser]
    mod managed {
        type Lexer = parse_it::CharLexer;
        type State = parse_it::TruncateState<usize>;

        pub Count(n: usize) -> usize {
            'a'{n} Expect<';'> => {
                state.push(n);
                n
            },
        }
    }

    #[parser]
    mod limits {
        type Lexer = parse_it::CharLexer;
        pub Nested -> () { '(' Nested ')' => (), 'a' => (), }
    }
}

#[test]
fn a_configured_entry_applies_limits_to_each_source_mode() {
    let source = "((a))";
    let parser = limits::Nested::default().with_limits(ResourceLimits {
        max_rule_depth: 2,
        ..ResourceLimits::default()
    });
    for error in [
        parser.parse(source).unwrap_err(),
        parser.parse_prefix(source).unwrap_err(),
        parser.check(source).unwrap_err(),
        parser.parse_recovering(source).errors.remove(0),
    ] {
        assert_eq!(error.kind(), ErrorKind::ResourceLimit);
    }
    let mut session = SyntaxSession::new(parser);
    for tree in [
        parser.parse_syntax(source),
        parser.parse_syntax_once(source),
        session.parse(source),
    ] {
        assert!(!tree.is_complete());
        assert_eq!(tree.diagnostics()[0].code, Some(ErrorKind::ResourceLimit));
    }

    let mut supplied = ParserState::new(source);
    assert!(parser.parse_stream(&mut supplied).is_ok());
    assert!(supplied.is_empty());
    assert!(ParseEntry::check_input(&parser, &ParserState::new(source), ()).is_ok());
}

#[test]
fn value_entries_support_prefix_stream_check_recovery_and_syntax() {
    let parser = arguments::Elements::default();
    assert_eq!(parser.parse("aa;", 2).unwrap(), ['a', 'a']);
    let prefix = parser.parse_prefix("aa;tail", 2).unwrap();
    assert_eq!(prefix.consumed, Span { start: 0, end: 3 });
    assert!(parser.check("aa?", 2).is_err());

    let mut session = ParserState::new("aa;a;");
    assert_eq!(parser.parse_stream(&mut session, 2).unwrap(), ['a', 'a']);
    assert_eq!(
        ParseEntry::parse_prefix_input(&parser, &mut session, (1,))
            .unwrap()
            .consumed,
        Span { start: 3, end: 5 }
    );

    let report = parser.parse_recovering("aa", 2);
    assert_eq!(report.output, Some(vec!['a', 'a']));
    assert_eq!(report.errors.len(), 1);
    let tree = parser.parse_syntax("aa", 2);
    assert!(tree.is_complete());
    assert_eq!(tree.diagnostics(), &[report.errors[0].diagnostic()]);
    assert!(!parser.parse_syntax_once("aa", 2).is_complete());

    let name = String::from("hello");
    let borrowed = arguments::Borrowed::default();
    assert_eq!(borrowed.parse("x", &name).unwrap(), 5);
    assert_eq!(
        borrowed.parse_recovering("x", name.as_str()).output,
        Some(5)
    );
}

#[test]
fn retry_factories_support_owned_arguments_without_clone() {
    let parser = arguments::MoveOnly::default();
    let calls = Cell::new(0);
    let factory = || {
        calls.set(calls.get() + 1);
        Owned(calls.get())
    };
    assert_eq!(parser.parse("x!", Owned(10)).unwrap(), Owned(10));
    assert_eq!(
        parser
            .parse_recovering("x!", replay_argument(factory))
            .output,
        Some(Owned(1))
    );
    let report = parser.parse_recovering("x", replay_argument(factory));
    assert_eq!(report.output, Some(Owned(3)));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(calls.get(), 3);
    assert!(parser.parse_syntax_once("x!", Owned(8)).is_complete());
    assert!(parser
        .parse_syntax("x", replay_argument(factory))
        .is_complete());
}

#[test]
fn managed_value_entries_commit_only_the_accepted_pass() {
    let parser = managed::Count::default();
    let mut state = TruncateState::default();
    assert!(parser.parse_with_state("aa;extra", &mut state, 2).is_err());
    assert!(state.as_slice().is_empty());
    assert!(parser.check_with_state("aa;", &mut state, 2).is_ok());
    assert!(state.as_slice().is_empty());
    assert!(parser
        .parse_syntax_with_state("aa", &mut state, 2)
        .is_complete());
    assert!(state.as_slice().is_empty());
    assert_eq!(
        parser
            .parse_prefix_with_state("aa;tail", &mut state, 2)
            .unwrap()
            .consumed
            .end,
        3
    );
    assert_eq!(
        parser
            .parse_recovering_with_state("aaa", &mut state, 3)
            .output,
        Some(3)
    );

    let mut session = parser.session_with_state("aa;a;", &mut state);
    assert_eq!(parser.parse_stream_with_state(&mut session, 2).unwrap(), 2);
    assert_eq!(parser.parse_stream_with_state(&mut session, 1).unwrap(), 1);
    assert!(session.is_empty());
    drop(session);
    assert_eq!(state.as_slice(), &[2, 3, 2, 1]);
}

#[test]
fn a_syntax_entry_measures_reads_after_its_own_start_position() {
    let parser = arguments::Elements::default();
    let mut input = ParserState::<CharLexer>::new("x;aaaa");
    {
        let mut farther = input.fork();
        while !farther.is_empty() {
            farther.parse_with(|token| Some(*token)).unwrap();
        }
    }
    input.parse_char('x').unwrap();
    let tree = ParseEntry::syntax_once_input(&parser, &input, (0,));
    assert_eq!(tree.dependency().inspected.start.get(), 1);
    assert_eq!(tree.dependency().inspected.end.get(), 3);
    assert_eq!(input.offset(), 1);
}
