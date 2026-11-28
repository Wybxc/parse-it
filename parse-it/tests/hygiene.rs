use parse_it as runtime;
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[lexer]
    #[parse_it(crate = "crate::runtime", parse_macros = "format")]
    mod lex {
        fn decorate(text: &str) -> String {
            text.to_uppercase()
        }

        pub Word -> String {
            r"[a-z]+" => format!("[{}]", self::decorate(self)),
        }
    }

    #[parser]
    #[parse_it(crate = "crate::runtime", parse_macros = "format")]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        fn decorate(c: char) -> String {
            c.to_uppercase().to_string()
        }

        macro_rules! opaque {
            (self) => { "literal" };
        }

        pub Formatting -> String {
            width:Width text:'a' => format!("{{{text:>width$}}}"),
        }

        Width -> usize { '2' => 2, }

        pub Word -> String {
            @'a' => {
                struct Local;
                impl Local {
                    fn value(&self) -> &Self { self }
                }
                let _ = Local.value();
                let __parse_it_capture = opaque!(self);
                format!("{} {}", self::decorate(self), __parse_it_capture)
            },
        }
    }
}

#[test]
fn capture_self_preserves_rust_paths_receivers_and_opaque_macro_tokens() {
    use parse_it::{LexIt, LexerState};

    let mut lexer = lex::Word::new();
    assert_eq!(
        lexer.try_next(&mut LexerState::new("words")).unwrap(),
        Some("[WORDS]".into())
    );
    assert_eq!(grammar::Word::default().parse("a").unwrap(), "A literal");
    assert_eq!(grammar::Formatting::default().parse("2a").unwrap(), "{ a}");
    grammar::Formatting::default().check("2a").unwrap();
}
