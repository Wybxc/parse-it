use parse_it::{parse_it, ParseIt, ParserState};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Digit -> u32 {
            @['1' | '2' | '3'] => self.to_digit(10).unwrap(),
        }

        pub Sum -> u32 {
            lhs:Sum '+' rhs:Digit => lhs + rhs,
            Digit => self,
        }
    }
}

#[test]
fn parse_reuses_a_parser_with_new_input() {
    let parser = grammar::Digit::default();

    assert_eq!(parser.parse("1").unwrap(), 1);
    assert_eq!(parser.parse("2").unwrap(), 2);
    assert!(parser.parse("x").is_err());
}

#[test]
fn parse_stream_reuses_a_left_recursive_parser_with_new_input() {
    let parser = grammar::Sum::default();
    let mut invalid = ParserState::new("x");
    let mut first = ParserState::new("1+2+3");
    let mut second = ParserState::new("2+3");

    assert!(parser.parse_stream(&mut invalid).is_err());
    assert_eq!(parser.parse_stream(&mut first).unwrap(), 6);
    assert!(first.is_empty());
    assert_eq!(parser.parse_stream(&mut second).unwrap(), 5);
    assert!(second.is_empty());
}
