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

        pub Conditional -> char {
            <char> if self.is_ascii_digit() => self,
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
fn check_skips_ordinary_construction_and_preserves_recognition() {
    let parser = grammar::Sum::default();
    BUILDS.with(|count| count.set(0));
    parser.check("a+(a+a)").unwrap();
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

    let parser = grammar::Conditional::default();
    assert!(parser.check("2").is_ok());
    assert_eq!(parser.check("q").unwrap_err().kind(), ErrorKind::Predicate);

    let parser = checked::Byte::default();
    assert!(parser.check("25").is_ok());
    assert_eq!(parser.check("256").unwrap_err().kind(), ErrorKind::Semantic);
}
