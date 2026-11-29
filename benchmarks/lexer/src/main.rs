use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use logos::Logos;
use parse_it::{
    lexer::RuleMatcher, parse_it, LexError, LexErrorKind, LexIt, LexerState, ParserState,
};

#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Token {
    #[token("let")]
    Let,
    #[regex("[A-Za-z_][A-Za-z_0-9]*")]
    Name,
    #[regex("[0-9]+")]
    Number,
    #[token("==")]
    DoubleEqual,
    #[token("=")]
    Equal,
    #[token("+")]
    Plus,
    #[regex(r"[ \t\n]+")]
    Space,
}

const RULES: &str = r#"
    pub Tokens -> super::Token {
        "let" => super::Token::Let,
        r"[A-Za-z_][A-Za-z_0-9]*" => super::Token::Name,
        r"[0-9]+" => super::Token::Number,
        "==" => super::Token::DoubleEqual,
        "=" => super::Token::Equal,
        r"\+" => super::Token::Plus,
        r"[ \t\n]+" => super::Token::Space,
    }
"#;

const PATTERNS: [&str; 7] = [
    "let",
    "[A-Za-z_][A-Za-z_0-9]*",
    "[0-9]+",
    "==",
    "=",
    r"\+",
    r"[ \t\n]+",
];

const KINDS: [Token; 7] = [
    Token::Let,
    Token::Name,
    Token::Number,
    Token::DoubleEqual,
    Token::Equal,
    Token::Plus,
    Token::Space,
];

macro_rules! lexer {
    ($name:ident, $backend:literal) => {
        parse_it! {
            #[lexer]
            #[parse_it(lexer_backend = $backend)]
            mod $name {
                use super::Token;
                pub Tokens -> Token {
                    "let" => Token::Let,
                    r"[A-Za-z_][A-Za-z_0-9]*" => Token::Name,
                    r"[0-9]+" => Token::Number,
                    "==" => Token::DoubleEqual,
                    "=" => Token::Equal,
                    r"\+" => Token::Plus,
                    r"[ \t\n]+" => Token::Space,
                }
            }
        }
    };
}

lexer!(nfa, "nfa");
lexer!(dense, "auto");
lexer!(embedded, "embedded");

/// Adapter for this lexer, whose tokens do not rely on a carried mode or prefix.
struct LogosTokens;

impl LexIt for LogosTokens {
    type Token<'src> = Token;

    fn new() -> Self {
        Self
    }

    fn try_next(&mut self, input: &mut LexerState<'_>) -> Result<Option<Token>, LexError> {
        let offset = input.offset();
        let mut lexer = Token::lexer(&input.source()[offset..]);
        let Some(result) = lexer.next() else {
            return Ok(None);
        };
        let span = lexer.span();
        while input.offset() < offset + span.end {
            input.bump().expect("Logos matched an in-bounds span");
        }
        input.finish_token(offset + span.start);
        result
            .map(Some)
            .map_err(|()| LexError::new(LexErrorKind::UnexpectedCharacter, input.span()))
    }
}

fn scan<'src, L: LexIt<Token<'src> = Token>>(
    text: &'src str,
    mut observe: impl FnMut(Token, std::ops::Range<usize>),
) {
    let mut lexer = L::new();
    let mut input = LexerState::new(text);
    while let Some(kind) = lexer.try_next(&mut input).unwrap() {
        let span = input.span();
        observe(kind, span.start..span.end);
    }
}

fn checksum(kind: Token, span: std::ops::Range<usize>, hash: &mut u64) {
    *hash = hash.rotate_left(9)
        ^ (kind as u64).wrapping_mul(0x9e37)
        ^ (span.start as u64).rotate_left(19)
        ^ span.end as u64;
}

fn measure<N>(mut run: impl FnMut() -> N, count: usize) -> Duration {
    let start = Instant::now();
    for _ in 0..count {
        black_box(run());
    }
    start.elapsed()
}

fn warm<'a, L: LexIt<Token<'a> = Token>>(source: &'a str) -> u64 {
    let mut hash = 0;
    scan::<L>(source, |kind, span| checksum(kind, span, &mut hash));
    hash
}

fn selector(matcher: &RuleMatcher, source: &str) -> u64 {
    let mut hash = 0;
    let mut input = LexerState::new(source);
    while !input.is_empty() {
        let pattern = input.run_rules(matcher).unwrap();
        let span = input.span();
        checksum(KINDS[pattern.as_usize()], span.start..span.end, &mut hash);
    }
    hash
}

fn buffered<'src, L: LexIt<Token<'src> = Token>>(source: &'src str) -> u64 {
    let mut hash = 0;
    let mut input = ParserState::<L>::new(source);
    while !input.is_empty() {
        let start = input.cursor();
        let kind = input.parse_type::<Token>().unwrap();
        let span = input.span_since(start);
        checksum(kind, span.start..span.end, &mut hash);
    }
    hash
}

fn logos(source: &str) -> u64 {
    let mut hash = 0;
    for (kind, range) in Token::lexer(source).spanned() {
        checksum(kind.unwrap(), range, &mut hash);
    }
    hash
}

fn cold<L>() -> Duration
where
    L: for<'src> LexIt<Token<'src> = Token> + 'static,
{
    let mut time = Duration::ZERO;
    for _ in 0..30 {
        time += std::thread::spawn(|| {
            let mut input = LexerState::new("let alpha = 123");
            let mut lexer = L::new();
            let start = Instant::now();
            black_box(lexer.try_next(&mut input).unwrap());
            start.elapsed()
        })
        .join()
        .unwrap();
    }
    time / 30
}

fn expansion(backend: &str) -> (Duration, usize) {
    let source =
        format!("#[lexer] #[parse_it(lexer_backend = {backend:?})] mod lexer {{ {RULES} }}");
    let expand = || {
        let parsed: parse_it_codegen::syntax::ParseIt = syn::parse_str(&source).unwrap();
        let module = parsed.mods.into_iter().next().unwrap();
        let parse_it_codegen::syntax::Mod::Lexer(lexer) = module else {
            panic!("lexer fixture")
        };
        lexer.compile().unwrap().expand().unwrap()
    };
    let size = expand().to_string().len();
    (measure(expand, 100) / 100, size)
}

fn automaton_sizes() {
    use regex_automata::{
        dfa::{dense, StartKind},
        nfa::thompson::NFA,
        MatchKind,
    };

    let nfa = NFA::new_many(&PATTERNS).unwrap();
    let dfa = dense::Builder::new()
        .configure(
            dense::Config::new()
                .start_kind(StartKind::Anchored)
                .match_kind(MatchKind::All),
        )
        .build_many(&PATTERNS)
        .unwrap();
    let (image, padding) = dfa.to_bytes_native_endian();
    println!(
        "automata: NFA {} bytes, dense {} bytes, one embedded image {} bytes",
        nfa.memory_usage(),
        dfa.memory_usage(),
        image.len() - padding
    );
}

fn main() {
    let source = "let alpha = 123 + beta9 == value42\nlet letter=1234567\n".repeat(8192);
    let count = std::env::var("PARSE_IT_LEX_CASES")
        .ok()
        .map_or(30, |count| count.parse().expect("positive iteration count"));
    assert!(count > 0);
    let matcher = RuleMatcher::new(&PATTERNS, true).unwrap();
    let checksum = logos(&source);
    assert_eq!(selector(&matcher, &source), checksum);
    assert_eq!(buffered::<dense::Tokens>(&source), checksum);
    assert_eq!(buffered::<LogosTokens>(&source), checksum);
    if let Ok(stage) = std::env::var("PARSE_IT_LEX_PROFILE") {
        let workload: &dyn Fn(&str) -> u64 = match stage.as_str() {
            "selector" => &|source| selector(&matcher, source),
            "dense" => &|source: &str| warm::<dense::Tokens>(source),
            "buffer" => &|source: &str| buffered::<dense::Tokens>(source),
            "logos" => &logos,
            _ => panic!("choose selector, dense, buffer, or logos"),
        };
        let time = measure(|| workload(black_box(&source)), count);
        println!("{stage} ran {count} scans in {time:?}");
        return;
    }
    let mut expected = Token::lexer(&source).spanned();
    scan::<nfa::Tokens>(&source, |kind, span| {
        assert_eq!(Some((Ok(kind), span)), expected.next())
    });
    assert_eq!(expected.next(), None);
    let mut expected = Token::lexer(&source).spanned();
    scan::<dense::Tokens>(&source, |kind, span| {
        assert_eq!(Some((Ok(kind), span)), expected.next())
    });
    assert_eq!(expected.next(), None);
    let mut expected = Token::lexer(&source).spanned();
    scan::<embedded::Tokens>(&source, |kind, span| {
        assert_eq!(Some((Ok(kind), span)), expected.next())
    });
    assert_eq!(expected.next(), None);

    let nfa = measure(|| warm::<nfa::Tokens>(black_box(source.as_str())), count);
    let dfa = measure(|| warm::<dense::Tokens>(black_box(source.as_str())), count);
    let image = measure(
        || warm::<embedded::Tokens>(black_box(source.as_str())),
        count,
    );
    let logos = measure(|| logos(black_box(&source)), count);
    let selection = measure(|| selector(&matcher, black_box(&source)), count);
    let buffer = measure(|| buffered::<dense::Tokens>(black_box(&source)), count);
    let logo_buffer = measure(|| buffered::<LogosTokens>(black_box(&source)), count);
    let mib = (source.len() * count) as f64 / (1024.0 * 1024.0);
    for (name, time) in [
        ("Thompson", nfa),
        ("Dense", dfa),
        ("Embedded", image),
        ("Logos", logos),
        ("Selector", selection),
        ("Buffer", buffer),
        ("Logos+buf", logo_buffer),
    ] {
        println!("{name:10} warm {:>8.1} MiB/s", mib / time.as_secs_f64());
    }
    for (name, time) in [
        ("Thompson", cold::<nfa::Tokens>()),
        ("Dense", cold::<dense::Tokens>()),
        ("Embedded", cold::<embedded::Tokens>()),
    ] {
        println!("{name:10} cold first token {time:?}");
    }
    automaton_sizes();
    for backend in ["nfa", "auto", "embedded"] {
        let (time, generated_bytes) = expansion(backend);
        println!("{backend:10} expansion {time:?}, {generated_bytes} rendered bytes");
    }
}
