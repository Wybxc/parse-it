use parse_it::{lexer::Span, parse_it, CharLexer, LexIt, LexerState};

parse_it! {
    #[lexer]
    mod lex {
        pub Keyword -> &'src str {
            "if" => "keyword",
            r"\p{Alphabetic}+" => self,
        }

        pub ChildRequired -> u8 {
            "a" => lex_one!(Digit),
        }

        Digit -> u8 {
            "1" => 1,
            ";" => break,
        }

        pub Tokens -> &'src str {
            r"\s+" => continue,
            r"\p{Alphabetic}+" => self,
            "\"" => {
                while lex!(Quoted).is_some() {}
                "quoted"
            },
        }

        Quoted {
            "\"" => break,
            r#"[^"]"# => (),
        }

    }

    #[lexer]
    #[parse_it(lexer_match = "ordered")]
    mod legacy {
        pub Keyword -> &'src str {
            "if" => "keyword",
            r"\p{Alphabetic}+" => self,
        }
    }

}

#[test]
fn generated_lexer_reports_a_utf8_error_after_skipped_trivia() {
    let mut lexer = lex::Tokens::new();
    let mut state = LexerState::new("é  🙂");

    assert_eq!(lexer.try_next(&mut state).unwrap(), Some("é"));
    assert_eq!(
        lexer.try_next(&mut state).unwrap_err().span,
        Span { start: 4, end: 8 }
    );
    assert_eq!(lexer.next(&mut state), None);
}

#[test]
fn generated_lexer_separates_clean_eof_from_an_unterminated_token() {
    let mut lexer = lex::Tokens::new();
    let mut complete = LexerState::new("\"é\" ");

    assert_eq!(lexer.try_next(&mut complete).unwrap(), Some("quoted"));
    assert_eq!(lexer.try_next(&mut complete).unwrap(), None);

    let mut incomplete = LexerState::new("\"é");
    assert_eq!(
        lexer.try_next(&mut incomplete).unwrap_err().span,
        Span { start: 3, end: 3 }
    );
    assert_eq!(lexer.next(&mut LexerState::new("\"é")), None);
}

#[test]
fn char_lexer_has_one_stable_end_event() {
    let mut lexer = CharLexer::new();
    let mut state = LexerState::new("é");
    assert_eq!(lexer.try_next(&mut state).unwrap(), Some('é'));
    assert_eq!(lexer.try_next(&mut state).unwrap(), None);
    assert_eq!(lexer.try_next(&mut state).unwrap(), None);
}

#[test]
fn maximal_munch_prefers_longer_input_and_declaration_order_breaks_ties() {
    let mut lexer = lex::Keyword::new();
    assert_eq!(lexer.next(&mut LexerState::new("if")), Some("keyword"));
    assert_eq!(lexer.next(&mut LexerState::new("ifdef")), Some("ifdef"));
    assert_eq!(lexer.next(&mut LexerState::new("ifé")), Some("ifé"));

    let mut lexer = legacy::Keyword::new();
    assert_eq!(lexer.next(&mut LexerState::new("ifdef")), Some("keyword"));
}

#[test]
fn required_sublexer_calls_report_early_stop() {
    let mut lexer = lex::ChildRequired::new();
    assert_eq!(lexer.try_next(&mut LexerState::new("a1")).unwrap(), Some(1));
    assert!(lexer.try_next(&mut LexerState::new("a;")).is_err());
}
