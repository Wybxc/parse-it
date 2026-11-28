use parse_it::{parse_it, ErrorKind, LexErrorKind, LexIt, LexerInput, ParseIt, Span, Spanned};

#[derive(Debug)]
pub enum Token<'src> {
    Name(&'src str),
    Number(&'src str),
    Punctuation,
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"[a-z]+" => Token::Name(self),
            r"[0-9]+" => Token::Number(self),
            r"::|[,;]" => Token::Punctuation,
        }

        pub Byte -> u8 {
            r"[0-9]+" =>? self.parse::<u8>(),
        }
    }

    #[parser]
    mod char_rules {
        type Lexer = parse_it::CharLexer;

        pub Flat -> (char, char, char) {
            @('a' ('b' 'c')) => self,
        }

        pub SilentFlat -> (char, char, char) {
            @'a' ~('x' 'y') @('b' 'c') => self,
        }

        pub TupleSlot -> ((char, char), char) {
            Pair @'c' => self,
        }

        Pair -> (char, char) {
            @'a' @'b' => self,
        }

        pub Selection -> char {
            @['+' | '-'] => self,
        }

        pub Typed -> (char, char) {
            'x' <char> <char> => self,
        }

        pub Bounded -> Vec<char> {
            @'a'{2,3} end => self,
        }

        pub EmptyTwice -> () {
            empty{2} end => (),
        }

        pub AggregateAndName -> (char, char) {
            named:'a' => (self, named),
        }

        pub IgnoreRun -> char {
            'a'* @'b' => self,
        }
    }

    #[parser]
    mod words {
        use super::{Spanned, Token};
        type Lexer = super::lex::Tokens;

        pub Qualified -> &'src str {
            Lexeme<Identifier ("::" Identifier)*> => self,
        }

        pub Location -> Spanned<&'src str> {
            Spanned<Identifier> => self,
        }

        pub ZeroWidth -> Spanned<()> {
            Spanned<empty> => self,
        }

        pub IdentOrKeyword -> &'src str {
            name:Identifier if name != "let" => name,
            "let" => "keyword",
        }

        pub Small -> u8 {
            Token::Number(text) =>? text.parse::<u8>(),
            Token::Number(_) => 0,
        }

        Identifier -> &'src str {
            Token::Name(name) => name,
        }
    }
}

#[test]
fn sequence_flattens_anonymous_slots_and_silence_preserves_their_order() {
    assert_eq!(
        char_rules::Flat::default().parse("abc").unwrap(),
        ('a', 'b', 'c')
    );
    assert_eq!(
        char_rules::SilentFlat::default().parse("axybc").unwrap(),
        ('a', 'b', 'c')
    );
    assert_eq!(
        char_rules::TupleSlot::default().parse("abc").unwrap(),
        (('a', 'b'), 'c')
    );
    assert_eq!(char_rules::Selection::default().parse("-").unwrap(), '-');
    assert_eq!(
        char_rules::Typed::default().parse("xéβ").unwrap(),
        ('é', 'β')
    );
    assert_eq!(
        char_rules::AggregateAndName::default().parse("a").unwrap(),
        ('a', 'a')
    );
    assert_eq!(char_rules::IgnoreRun::default().parse("aaab").unwrap(), 'b');
}

#[test]
fn bounded_repetition_can_be_empty_and_never_reads_past_its_bound() {
    let parser = char_rules::Bounded::default();
    assert_eq!(parser.parse("aa").unwrap(), vec!['a', 'a']);
    assert_eq!(parser.parse("aaa").unwrap(), vec!['a', 'a', 'a']);
    assert!(parser.parse("a").is_err());
    assert!(parser.parse("aaaa").is_err());
    assert!(char_rules::EmptyTwice::default().parse("").is_ok());
}

#[test]
fn spans_and_lexemes_use_original_bytes_and_exclude_outer_trivia() {
    let source = String::from("  foo  ::  bar \n");
    let raw = words::Qualified::default().parse(&source).unwrap();
    assert_eq!(raw, "foo  ::  bar");
    assert!(std::ptr::eq(raw.as_ptr(), source[2..].as_ptr()));

    let location = words::Location::default().parse("  hello ").unwrap();
    assert_eq!(
        location,
        Spanned {
            value: "hello",
            span: Span { start: 2, end: 7 }
        }
    );
    assert_eq!(
        words::ZeroWidth::default().parse("  ").unwrap().span,
        Span::empty(0)
    );
}

#[test]
fn predicates_backtrack_but_fallible_actions_report_semantic_failures() {
    let identifier = words::IdentOrKeyword::default();
    assert_eq!(identifier.parse("foo").unwrap(), "foo");
    assert_eq!(identifier.parse("let").unwrap(), "keyword");

    let small = words::Small::default();
    assert_eq!(small.parse("42").unwrap(), 42);
    let error = small.parse(" 256 ").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Semantic);
    assert_eq!(error.span, Span { start: 1, end: 4 });
    assert!(error.to_string().contains("too large"));

    let error = lex::Byte::new()
        .try_next(&mut LexerInput::new("256"))
        .unwrap_err();
    assert_eq!(error.kind, LexErrorKind::InvalidLiteral);
    assert_eq!(error.span, Span { start: 0, end: 3 });
}
