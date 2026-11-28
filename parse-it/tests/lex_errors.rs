use parse_it::{lexer::Span, parse_it, CharLexer, LexIt, LexerState};

parse_it! {
    #[lexer]
    mod lex {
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
