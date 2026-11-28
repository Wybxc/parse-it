use parse_it::{parse_it, ParseIt, ParserState};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub ZeroOrMore -> Vec<()> {
            Item* => self,
        }

        pub OneOrMore -> Vec<()> {
            Item+ => self,
        }

        pub Guarded -> usize {
            (&'é' 'é')* => self.len(),
        }

        Item -> () {
            'é' => (),
            &'b' => (),
        }
    }

    #[lexer]
    mod lex {
        pub Tokens -> u8 {
            "é" => 1,
            r"$" => 0,
        }
    }

    #[parser]
    mod token_grammar {
        type Lexer = super::lex::Tokens;

        pub Values -> Vec<u8> {
            @<u8>* => self,
        }
    }
}

#[test]
fn repetition_counts_only_consuming_matches() {
    let zero_or_more = grammar::ZeroOrMore::default();
    let one_or_more = grammar::OneOrMore::default();

    let mut state = ParserState::new("ééb");
    assert_eq!(zero_or_more.parse_stream(&mut state).unwrap().len(), 2);
    assert_eq!(state.parse_char('b').unwrap(), 'b');
    assert!(state.is_empty());

    assert!(zero_or_more.parse_prefix("b").unwrap().output.is_empty());
    assert_eq!(one_or_more.parse_prefix("éb").unwrap().output.len(), 1);
    assert!(one_or_more.parse("b").is_err());
    assert!(one_or_more.parse("").is_err());
    assert_eq!(
        grammar::Guarded::default()
            .parse_prefix("ééb")
            .unwrap()
            .output,
        2
    );
}

#[test]
fn a_zero_width_token_can_end_repetition_after_a_consuming_token() {
    let parser = token_grammar::Values::default();

    assert_eq!(parser.parse("é").unwrap(), vec![1]);
    assert!(parser.parse("").unwrap().is_empty());
}
