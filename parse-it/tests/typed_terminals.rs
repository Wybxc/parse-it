use parse_it::{parse_it, ParseIt};

#[derive(Clone, Debug)]
pub struct Word(String);

parse_it! {
    #[lexer]
    mod lex {
        use super::Word;
        use parse_it::lexer::TryConvert;

        pub enum Token<'a> {
            Word(&'a str),
            Punctuation,
        }

        impl TryConvert<Word> for Token<'_> {
            fn try_convert(&self) -> Option<Word> {
                match self {
                    Self::Word(text) => Some(Word(text.to_string())),
                    Self::Punctuation => None,
                }
            }
        }

        pub Words -> Token<'src> {
            r"\s+" => continue,
            r"[a-z]+" => Token::Word(self),
            "!" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::Word;

        type Lexer = super::lex::Words;

        pub WordValue -> Word {
            <Word> => self,
        }
    }
}

#[test]
fn typed_terminal_converts_the_generated_lexer_token() {
    let parser = grammar::WordValue::default();

    assert_eq!(parser.parse("  forest").unwrap().0, "forest");
    assert!(parser.parse("!").is_err());
    assert!(parser.parse("").is_err());
}
