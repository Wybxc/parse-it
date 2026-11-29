use std::cell::Cell;

use parse_it::{parse_it, ErrorKind, ParseIt};

thread_local! {
    static BUILDS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, PartialEq, Eq)]
pub struct Evaluated(usize);

parse_it! {
    #[parser]
    mod grammar {
        use super::{Evaluated, BUILDS};
        type Lexer = parse_it::CharLexer;

        pub Sum -> Evaluated {
            lhs:Sum '+' value:Term => Evaluated(lhs.0 + value.0),
            lhs:Sum '-' value:Term => Evaluated(lhs.0.saturating_sub(value.0)),
            Term => self,
        }

        Term -> Evaluated {
            'a' => {
                BUILDS.with(|count| count.set(count.get() + 1));
                Evaluated(1)
            },
            '(' Sum ')' => self,
        }

        pub Mixed -> String {
            left:Mixed '^' right:Mixed => format!("({left}^{right})"),
            'a' => String::from("a"),
        }

        pub Conditional -> char {
            <char> if self.is_ascii_digit() => self,
        }

        pub Filter -> Evaluated {
            Term digit:<char> if digit.is_ascii_digit() => self.0,
        }
    }

    #[lexer]
    mod lex {
        pub Numbers -> &'src str {
            r"\d+" => self,
        }
    }

    #[parser]
    mod checked {
        type Lexer = super::lex::Numbers;

        pub Byte -> u8 {
            <&'src str> =>? self.parse(),
        }
    }
}

#[test]
fn direct_left_recursion_moves_non_clone_outputs_and_preserves_order() {
    let parser = grammar::Sum::default();
    assert_eq!(parser.parse("a+a-a+a").unwrap(), Evaluated(2));
    assert_eq!(parser.parse("a+(a+a)").unwrap(), Evaluated(3));
    let source = "a+".repeat(99_999) + "a";
    assert_eq!(parser.parse(&source).unwrap(), Evaluated(100_000));
    let error = parser.parse("a+").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(error.span.start, 2);
}

#[test]
fn a_rule_containing_left_and_right_recursion_keeps_the_first_maximal_derivation() {
    let parser = grammar::Mixed::default();
    assert_eq!(parser.parse("a^a^a").unwrap(), "(a^(a^a))");
    parser.check("a^a^a").unwrap();
    assert!(parser.parse("a^a^").is_err());
}

#[test]
fn check_skips_ordinary_construction_and_preserves_recognition() {
    let parser = grammar::Sum::default();
    BUILDS.with(|count| count.set(0));
    parser.check("a+(a+a)").unwrap();
    assert_eq!(BUILDS.with(Cell::get), 0);
    assert!(parser.parse_syntax("a+(a+a)").is_complete());
    assert_eq!(BUILDS.with(Cell::get), 0);
    parser.parse("a+(a+a)").unwrap();
    assert_eq!(BUILDS.with(Cell::get), 3);

    for input in ["", "a", "a+a-a", "(a)", "a+", "a(", "é", "(a+a"] {
        assert_eq!(
            parser.check(input).is_ok(),
            parser.parse(input).is_ok(),
            "{input}"
        );
    }

    let filter = grammar::Filter::default();
    BUILDS.with(|count| count.set(0));
    filter.check("a2").unwrap();
    assert_eq!(filter.check("aq").unwrap_err().kind(), ErrorKind::Predicate);
    assert!(filter.parse_syntax("a2").is_complete());
    assert_eq!(BUILDS.with(Cell::get), 0);
    assert_eq!(filter.parse("a2").unwrap(), Evaluated(1));
    assert_eq!(BUILDS.with(Cell::get), 1);

    let parser = grammar::Conditional::default();
    assert!(parser.check("2").is_ok());
    assert_eq!(parser.check("q").unwrap_err().kind(), ErrorKind::Predicate);

    let parser = checked::Byte::default();
    assert!(parser.check("25").is_ok());
    assert_eq!(parser.check("256").unwrap_err().kind(), ErrorKind::Semantic);
    assert!(!parser.parse_syntax("256").is_complete());
}

parse_it! {
    #[parser]
    mod mutual {
        type Lexer = parse_it::CharLexer;

        pub A -> String {
            b:B 'a' => b + "a",
            'x' => "x".into(),
        }
        pub B -> String {
            a:A 'b' => a + "b",
            'y' => "y".into(),
        }

        pub Three -> usize {
            n:Two 'a' => n + 1,
        }
        Two -> usize {
            n:One 'b' => n + 1,
        }
        One -> usize {
            n:Three 'c' => n + 1,
            empty => 0,
        }

        pub Focus -> () {
            &'z' Other 'z' => (),
            'x' => (),
        }
        pub Other -> () {
            Focus 'a' => (),
            'x' =>? Err::<(), _>("unwanted semantic action"),
        }

        pub Committed -> () {
            Partner '+' ^ 'n' => (),
            'n' => (),
        }
        Partner -> () {
            Committed '-' 'n' => (),
            'b' => (),
        }
    }
}

#[test]
fn mutual_recursion_grows_only_demanded_seeds_and_keeps_heads_independent() {
    let a = mutual::A::default();
    let b = mutual::B::default();
    assert_eq!(a.parse("xbaba").unwrap(), "xbaba");
    assert_eq!(a.parse("yaba").unwrap(), "yaba");
    assert_eq!(b.parse("xbab").unwrap(), "xbab");
    assert_eq!(b.parse("yab").unwrap(), "yab");
    for source in ["", "x", "y", "ya", "xbab", "xbababa", "yay"] {
        assert_eq!(a.check(source).is_ok(), a.parse(source).is_ok());
        assert_eq!(b.check(source).is_ok(), b.parse(source).is_ok());
    }
    let partial = a.parse("xab").unwrap_err();
    assert_eq!(partial.span.start, 1);

    assert_eq!(mutual::Three::default().parse("bacba").unwrap(), 5);
    mutual::Three::default().check("ba").unwrap();
    mutual::Focus::default().parse("x").unwrap();
    assert_eq!(
        mutual::Other::default().parse("x").unwrap_err().kind(),
        ErrorKind::Semantic
    );

    let failure = mutual::Committed::default().parse("b+").unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(failure.span.start, 2);
}
