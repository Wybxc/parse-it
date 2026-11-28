use parse_it::{lexer::Span, parse_it, CharLexer, LexIt, LexerState};

parse_it! {
    #[lexer]
    mod lex {
        pub Tokens -> &'lex str {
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

        pub EndMarker -> &'static str {
            r"$" => "end",
        }

        pub NoProgress -> () {
            r"" => continue,
        }
    }
}

#[test]
fn generated_lexer_reports_a_utf8_error_after_skipped_trivia() {
    let lexer = lex::Tokens::new();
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
    let lexer = lex::Tokens::new();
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
fn fallible_lexing_preserves_matches_at_eof_and_the_default_adapter() {
    assert_eq!(
        lex::EndMarker::new()
            .try_next(&mut LexerState::new(""))
            .unwrap(),
        Some("end")
    );

    let lexer = CharLexer::new();
    let mut state = LexerState::new("é");
    assert_eq!(lexer.try_next(&mut state).unwrap(), Some('é'));
    assert_eq!(lexer.try_next(&mut state).unwrap(), None);
}

#[test]
fn a_zero_width_skip_reports_a_lexical_error_instead_of_looping() {
    let lexer = lex::NoProgress::new();
    let mut state = LexerState::new("é");
    assert_eq!(
        lexer.try_next(&mut state).unwrap_err().span,
        Span { start: 0, end: 2 }
    );
}
