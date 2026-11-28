use parse_it::{lexer::Span, parse_it, ErrorKind, Expected, ParseIt, Severity, SourceLocation};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Alternatives -> () {
            'é' 'x' 'z' => (),
            'é' 'x' => (),
            'é' 'y' => (),
            'q' => (),
        }

        pub Character -> () { 'é' => (), }

        pub Group -> () { ('[' 'a' ']')* => (), }

        pub Optional -> () { ('a' 'x')? 'a' 'b' => (), }

        pub Negative -> () { !'x' 'y' => (), }

        pub Probed -> () { &Fragment Fragment '!' => (), }

        Fragment -> () {
            'a' 'b' 'c' => (),
            'a' => (),
        }

        pub Sum -> u32 {
            (Padding lhs:Sum) '+' rhs:Digit => lhs + rhs,
            Digit => self,
        }

        Padding -> () { ' '? => (), }

        Digit -> u32 { @['1' | '2'] => self.to_digit(10).unwrap(), }

        pub NullableSeed -> usize {
            n:NullableSeed 'a' => n + 1,
            'b'? => 0,
        }

        pub Newline -> () { '\n' => (), }
    }

    #[lexer]
    mod lexer {
        pub enum Token {
            Word,
            Quoted,
            Punctuation,
        }

        impl parse_it::lexer::TryConvert<u32> for Token {
            fn try_convert(&self) -> Option<u32> {
                matches!(self, Self::Word).then_some(1)
            }
        }

        pub Tokens -> Token {
            r"\s+" => continue,
            r"\p{Alphabetic}+" => Token::Word,
            "!" => Token::Punctuation,
            "\"" => {
                while lex!(Quoted).is_some() {}
                Token::Quoted
            },
        }

        Quoted {
            "\"" => break,
            r#"[^"]"# => (),
        }
    }

    #[parser]
    mod token_grammar {
        use super::lexer::Token;

        type Lexer = super::lexer::Tokens;

        pub Literal -> () { "é" => (), }

        pub LiteralSequence -> usize { word:"é" '!' => word.len(), }

        pub Pattern -> () { Token::Word => (), }

        #[label("identifier")]
        pub Labeled -> () { Token::Word '!' => (), }

        pub Typed -> u32 { <u32> => self, }
    }
}

#[test]
fn diagnostics_keep_the_farthest_position_and_merge_ordered_expectations() {
    let source = "é🙂";
    let error = grammar::Alternatives::default().parse(source).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedToken);
    assert_eq!(error.span, Span { start: 2, end: 6 });
    assert_eq!(error.found(source), Some("🙂"));
    assert_eq!(
        error.expected(),
        &[Expected::Char('x'), Expected::Char('y')]
    );
    assert_eq!(
        error.to_string(),
        "unexpected token at bytes 2..6 (expected 'x' or 'y')"
    );
}

#[test]
fn complete_parsing_distinguishes_trailing_input_from_a_deeper_eof_failure() {
    let parser = grammar::Character::default();
    assert_eq!(
        parser.parse_prefix("é🙂").unwrap().consumed,
        Span { start: 0, end: 2 }
    );
    let error = parser.parse("é🙂").unwrap_err();
    assert_eq!(error.expected(), &[Expected::EndOfInput]);
    assert_eq!(error.span, Span { start: 2, end: 6 });

    let parser = grammar::Group::default();
    assert_eq!(
        parser.parse_prefix("[a").unwrap().consumed,
        Span { start: 0, end: 0 }
    );
    let error = parser.parse_complete("[a").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(error.span, Span { start: 2, end: 2 });
    assert_eq!(error.expected(), &[Expected::Char(']')]);
    assert!(grammar::Newline::default().parse_complete("\n").is_ok());
}

#[test]
fn speculative_parsing_rolls_back_input_and_keeps_the_right_diagnostics() {
    assert!(grammar::Optional::default().parse_complete("ab").is_ok());

    let parser = grammar::Negative::default();
    let error = parser.parse("z").unwrap_err();
    assert_eq!(error.expected(), &[Expected::Char('y')]);
    let error = parser.parse("x").unwrap_err();
    assert_eq!(error.expected(), &[Expected::NegativeLookahead]);
    assert_eq!(error.found("x"), Some("x"));

    let error = grammar::Probed::default().parse("ab?").unwrap_err();
    assert_eq!(error.expected(), &[Expected::Char('c')]);
    assert_eq!(error.span, Span { start: 2, end: 3 });
}

#[test]
fn left_recursion_grows_grouped_and_nullable_seeds_and_reports_the_failed_suffix() {
    let parser = grammar::Sum::default();
    assert_eq!(parser.parse_complete("1+2+1").unwrap(), 4);

    let error = parser.parse_complete("1+").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(error.span, Span { start: 2, end: 2 });
    assert_eq!(
        error.expected(),
        &[Expected::Char('1'), Expected::Char('2')]
    );

    let parser = grammar::NullableSeed::default();
    assert_eq!(parser.parse_complete("").unwrap(), 0);
    assert_eq!(parser.parse_complete("aaa").unwrap(), 3);
}

#[test]
fn token_lexer_preserves_trivia_utf8_and_nested_token_spans() {
    let parser = token_grammar::Literal::default();
    assert_eq!(
        token_grammar::LiteralSequence::default()
            .parse_complete("é !")
            .unwrap(),
        2
    );
    assert!(parser.parse_complete("é\n  ").is_ok());

    let error = parser.parse_complete("é 🙂").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Lexical);
    assert_eq!(error.span, Span { start: 3, end: 7 });
    assert_eq!(error.found("é 🙂"), Some("🙂"));

    let error = parser.parse(" \"é").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Lexical);
    assert_eq!(error.span, Span { start: 4, end: 4 });
    assert_eq!(error.found(" \"é"), None);

    let quoted = " \"é\"";
    let error = parser.parse(quoted).unwrap_err();
    assert_eq!(error.span, Span { start: 1, end: 5 });
    assert_eq!(error.found(quoted), Some("\"é\""));
    assert_eq!(error.expected(), &[Expected::Literal("é".into())]);

    let error = token_grammar::Pattern::default().parse(quoted).unwrap_err();
    assert!(matches!(
        error.expected(),
        [Expected::Pattern(pattern)] if pattern.replace(' ', "") == "Token::Word"
    ));

    let error = token_grammar::Typed::default().parse(quoted).unwrap_err();
    assert_eq!(error.expected(), &[Expected::Type("u32")]);
}

#[test]
fn diagnostic_labels_use_token_boundaries_and_render_unicode_locations() {
    let parser = token_grammar::Labeled::default();
    let source = "  \n\t!";
    let error = parser.parse(source).unwrap_err();
    assert_eq!(error.expected(), &[Expected::Label("identifier")]);
    let diagnostic = error
        .with_label(Span { start: 0, end: 2 }, "start of statement")
        .diagnostic();
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.code, Some(ErrorKind::UnexpectedToken));
    assert_eq!(diagnostic.primary, Span { start: 4, end: 5 });
    let rendered = diagnostic.render(source);
    assert!(rendered.contains("expected identifier"), "{rendered}");
    assert!(rendered.contains("2:2"), "{rendered}");
    assert!(rendered.contains("1:1 start of statement"), "{rendered}");
    assert_eq!(
        parser.check("é").unwrap_err().expected(),
        &[Expected::Char('!')]
    );
    assert_eq!(
        SourceLocation::at("é🙂", 2),
        Some(SourceLocation { line: 1, column: 2 })
    );
    assert!(SourceLocation::at("é🙂", 3).is_none());
}
