#[cfg(feature = "v03")]
mod v03 {
    use parse_it::{LexIt, LexerState, ParseIt, ParserState};

    parse_it::parse_it! {
        #[lexer]
        mod lex {
            #[derive(Clone)]
            pub enum Token { Number(u32), Other }

            pub Tokens -> Token {
                r"[0-9]{1,5}" => Token::Number(self.parse().unwrap()),
                r"(?s:.)" => Token::Other,
            }
        }
        #[parser]
        mod grammar {
            use super::lex::Token;
            type Lexer = super::lex::Tokens;

            Number -> u32 { Token::Number(value) => value, }
            pub List -> Vec<u32> {
                first:Number rest:(',' Number)* =>
                    std::iter::once(first).chain(rest).collect(),
            }
        }
    }

    pub(super) fn parse(source: &str) -> Option<Vec<u32>> {
        let mut input = ParserState::new(source);
        let values = grammar::List::default().parse_stream(&mut input).ok()?;
        input.is_empty().then_some(values)
    }

    pub(super) fn scan(source: &str) -> (usize, u64) {
        let lexer = lex::Tokens::new();
        let mut input = LexerState::new(source);
        let mut tokens = 0;
        let mut sum = 0;
        while let Some(token) = lexer.next(&mut input) {
            tokens += 1;
            if let lex::Token::Number(value) = token {
                sum += u64::from(value);
            }
        }
        (tokens, sum)
    }
}

#[cfg(feature = "v04")]
mod v04 {
    use parse_it04::{LexIt, LexerInput, ParseIt};

    parse_it04::parse_it! {
        #[lexer]
        #[parse_it(crate = "::parse_it04")]
        mod lex {
            pub enum Token { Number(u32), Other }

            pub Tokens -> Token {
                r"[0-9]{1,5}" => Token::Number(self.parse().unwrap()),
                r"(?s:.)" => Token::Other,
            }
        }
        #[parser]
        #[parse_it(crate = "::parse_it04")]
        mod grammar {
            use super::lex::Token;
            type Lexer = super::lex::Tokens;

            Number -> u32 { Token::Number(value) => value, }
            pub List -> Vec<u32> {
                first:Number rest:(',' Number)* =>
                    std::iter::once(first).chain(rest).collect(),
            }
        }
    }

    pub(super) fn parse(source: &str) -> Option<Vec<u32>> {
        grammar::List::default().parse(source).ok()
    }

    pub(super) fn scan(source: &str) -> (usize, u64) {
        let mut lexer = lex::Tokens::new();
        let mut input = LexerInput::new(source);
        let mut tokens = 0;
        let mut sum = 0;
        while let Some(token) = lexer.try_next(&mut input).unwrap() {
            tokens += 1;
            if let lex::Token::Number(value) = token {
                sum += u64::from(value);
            }
        }
        (tokens, sum)
    }
}

#[cfg(feature = "pest-engine")]
mod pest_engine {
    use pest::Parser;

    #[derive(pest_derive::Parser)]
    #[grammar_inline = r#"
        list = { SOI ~ number ~ ("," ~ number)* ~ EOI }
        number = @{ ASCII_DIGIT{1,5} }
    "#]
    struct Grammar;

    pub(super) fn parse(source: &str) -> Option<Vec<u32>> {
        let list = Grammar::parse(Rule::list, source).ok()?.next()?;
        Some(
            list.into_inner()
                .filter(|pair| pair.as_rule() == Rule::number)
                .map(|pair| pair.as_str().parse().unwrap())
                .collect(),
        )
    }
}

#[cfg(feature = "chumsky-engine")]
mod chumsky_engine {
    use chumsky::prelude::*;

    pub(super) fn parse(source: &str) -> Option<Vec<u32>> {
        any::<_, extra::Default>()
            .filter(|ch: &char| ch.is_ascii_digit())
            .repeated()
            .at_least(1)
            .at_most(5)
            .to_slice()
            .map(|digits: &str| digits.parse().unwrap())
            .separated_by(just(','))
            .at_least(1)
            .collect::<Vec<_>>()
            .then_ignore(end())
            .parse(source)
            .into_output()
    }
}

#[cfg(feature = "manual")]
fn manual(source: &str) -> Option<Vec<u32>> {
    source
        .split(',')
        .map(|part| {
            if !(1..=5).contains(&part.len()) || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        })
        .collect()
}

pub type Workload<T> = (&'static str, fn(&str) -> T);
pub type Engine = Workload<Option<Vec<u32>>>;

pub const ENGINES: &[Engine] = &[
    #[cfg(feature = "v03")]
    ("parse-it 0.3.0", v03::parse),
    #[cfg(feature = "v04")]
    ("parse-it 0.4.0", v04::parse),
    #[cfg(feature = "pest-engine")]
    ("Pest 2.8.3", pest_engine::parse),
    #[cfg(feature = "chumsky-engine")]
    ("Chumsky 0.12.0", chumsky_engine::parse),
    #[cfg(feature = "manual")]
    ("handwritten", manual),
];

pub const LEXERS: &[Workload<(usize, u64)>] = &[
    #[cfg(feature = "v03")]
    ("parse-it 0.3.0", v03::scan),
    #[cfg(feature = "v04")]
    ("parse-it 0.4.0", v04::scan),
];
