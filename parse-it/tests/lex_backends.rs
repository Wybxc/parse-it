use parse_it::{parse_it, LexIt, LexerState, Span};

macro_rules! lexer {
    ($name:ident, $backend:literal) => {
        parse_it! {
            #[lexer]
            #[parse_it(lexer_backend = $backend)]
            mod $name {
                pub Tokens -> u8 {
                    "let" => 0,
                    r"[\p{Alphabetic}_]+" => 1,
                    r"(?mR:^#)" => 2,
                    "#" => 3,
                    "==" => 4,
                    "=" => 5,
                    r"\s+" => continue,
                }
            }
        }
    };
}

lexer!(auto, "auto");
lexer!(nfa, "nfa");
lexer!(image, "embedded");

parse_it! {
    #[lexer]
    #[parse_it(lexer_backend = "embedded")]
    mod unicode_fallback {
        pub Tokens -> u8 {
            r"\bλ\b" => 0,
            r"\p{Alphabetic}+" => 1,
            " " => continue,
        }
    }
}

fn scan<L: for<'src> LexIt<Token<'src> = u8>>(source: &str) -> Vec<(u8, Span)> {
    let mut input = LexerState::new(source);
    let mut lexer = L::new();
    let mut tokens = Vec::new();
    while let Some(token) = lexer.try_next(&mut input).unwrap() {
        tokens.push((token, input.span()));
    }
    tokens
}

#[test]
fn generated_backends_preserve_tokens_and_source_spans() {
    let input = "let λ letλ == = #\r\n#é";
    let expected = scan::<nfa::Tokens>(input);
    assert_eq!(scan::<auto::Tokens>(input), expected);
    assert_eq!(scan::<image::Tokens>(input), expected);
    assert_eq!(
        scan::<unicode_fallback::Tokens>("λ λé")
            .iter()
            .map(|&(token, _)| token)
            .collect::<Vec<_>>(),
        [0, 1]
    );
}
