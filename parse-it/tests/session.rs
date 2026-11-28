use std::cell::Cell;

use parse_it::{
    parse_it, CharLexer, ErrorKind, LexError, LexErrorKind, LexIt, LexerInput, ParseIt,
    ParserState, ResourceLimits, Span,
};

#[derive(Debug, PartialEq, Eq)]
pub struct Word<'src>(&'src str);

#[derive(Debug, PartialEq, Eq)]
pub struct Program<'src> {
    indent: usize,
    words: Vec<Word<'src>>,
}

pub enum Token<'src> {
    Indent(usize),
    Word(&'src str),
}

pub struct Indented {
    pending: usize,
}

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

impl LexIt for Indented {
    type Token<'src> = Token<'src>;

    fn new() -> Self {
        Self { pending: 2 }
    }

    fn try_next<'src>(
        &mut self,
        input: &mut LexerInput<'src>,
    ) -> Result<Option<Token<'src>>, LexError> {
        READS.with(|reads| reads.set(reads.get() + 1));
        if self.pending > 0 {
            self.pending -= 1;
            input.virtual_token();
            return Ok(Some(Token::Indent(self.pending)));
        }
        Ok(input.bump().map(|_| Token::Word(input.lexeme())))
    }
}

pub struct InfiniteVirtual;

impl LexIt for InfiniteVirtual {
    type Token<'src> = u8;

    fn new() -> Self {
        Self
    }

    fn try_next<'src>(&mut self, input: &mut LexerInput<'src>) -> Result<Option<u8>, LexError> {
        input.virtual_token();
        Ok(Some(0))
    }
}

parse_it! {
    #[parser]
    mod grammar {
        use super::{Program, Token, Word};

        type Lexer = super::Indented;

        pub ParseProgram -> Program<'src> {
            Token::Indent(_)* WordRule+ '!' end => unreachable!(),
            indent:Token::Indent(level)* words:WordRule+ end => Program { indent: indent.len(), words },
        }

        WordRule -> Word<'src> {
            Token::Word(text) => Word(text),
        }
    }

    #[parser]
    mod virtual_grammar {
        type Lexer = super::InfiniteVirtual;

        pub Infinite -> Vec<u8> { @<u8>* => self, }
    }

    #[lexer]
    mod lex {
        pub Tokens -> () { "a" => (), }
    }

    #[parser]
    mod failures {
        type Lexer = super::lex::Tokens;

        pub Optional -> () { 'a'? => (), }
        pub Repeated -> () { 'a'* => (), }
        pub Alternative -> () { 'a' => (), empty => (), }
        pub Lookahead -> () { !'a' => (), }
    }
}

#[test]
fn stateful_non_clone_lexer_feeds_each_token_once_across_forks() {
    READS.with(|reads| reads.set(0));
    let source = String::from("éβ");
    let parser = grammar::ParseProgram::default();
    let parsed = parser.parse(&source).unwrap();
    assert_eq!(
        parsed,
        Program {
            indent: 2,
            words: vec![Word("é"), Word("β")]
        }
    );
    assert!(std::ptr::eq(parsed.words[0].0.as_ptr(), source.as_ptr()));
    assert_eq!(READS.with(Cell::get), 5);
    assert_eq!(std::mem::size_of_val(&parser), 0);
}

#[test]
fn mismatch_does_not_advance_and_cross_input_checkpoints_are_rejected() {
    let mut state = ParserState::<CharLexer>::new("é");
    let start = state.cursor();
    let error = state.parse_char('a').unwrap_err();
    assert_eq!(error.span, Span { start: 0, end: 2 });
    assert_eq!(state.cursor(), start);
    assert_eq!(state.parse_char('é').unwrap(), 'é');
    assert_eq!(state.cursor().token_index().get(), 1);

    let other = ParserState::<CharLexer>::new("other");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.advance_to_cursor(other.cursor())
    }))
    .is_err());
}

#[test]
fn recoverable_lexical_errors_are_fatal_without_a_recovery_boundary() {
    let input = "🙂";
    let errors = [
        failures::Optional::default()
            .parse_prefix(input)
            .unwrap_err(),
        failures::Repeated::default()
            .parse_prefix(input)
            .unwrap_err(),
        failures::Alternative::default()
            .parse_prefix(input)
            .unwrap_err(),
        failures::Lookahead::default()
            .parse_prefix(input)
            .unwrap_err(),
    ];
    for error in errors {
        assert_eq!(error.kind(), ErrorKind::Lexical);
        assert_eq!(
            error.lexical().unwrap().kind,
            LexErrorKind::UnexpectedCharacter
        );
        assert_eq!(error.found(input), Some(input));
    }
}

#[test]
fn infinite_virtual_tokens_end_with_a_nonrecoverable_error() {
    let mut state = ParserState::with_limits(
        "",
        ResourceLimits {
            max_virtual_tokens: 3,
            ..ResourceLimits::default()
        },
    );
    let error = virtual_grammar::Infinite::default()
        .parse_stream(&mut state)
        .unwrap_err();
    let lexical = error.lexical().unwrap();
    assert_eq!(lexical.kind, LexErrorKind::NoProgress);
    assert!(!lexical.is_recoverable());
    assert_eq!(lexical.span, Span::empty(0));
}

#[test]
fn concurrent_sessions_have_distinct_checkpoint_identities() {
    let checkpoints = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    (0..128)
                        .map(|_| ParserState::<CharLexer>::new("").cursor())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect::<std::collections::HashSet<_>>()
    });
    assert_eq!(checkpoints.len(), 4 * 128);
}
