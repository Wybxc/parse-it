//! # Parse It
//!
//! *A user-friendly, opinionated parser generator for Rust.*
//!
//! ## Example
//!
//! ```rust
//! use parse_it::{ParseIt, parse_it};
//!
//! #[derive(Debug, Clone)]
//! pub enum Instr {
//!     Left,
//!     Right,
//!     Incr,
//!     Decr,
//!     Read,
//!     Write,
//!     Loop(Vec<Self>),
//! }
//!
//! parse_it! {
//!     #[parser]
//!     mod parse {
//!         use super::Instr;
//!
//!         type Lexer = parse_it::CharLexer;
//!
//!         pub Brainfuck -> Vec<Instr> {
//!             Primitive* => self,
//!         }
//!
//!         Primitive -> Instr {
//!             '<' => Instr::Left,
//!             '>' => Instr::Right,
//!             '+' => Instr::Incr,
//!             '-' => Instr::Decr,
//!             ',' => Instr::Read,
//!             '.' => Instr::Write,
//!             '[' Primitive+ ']' => Instr::Loop(self)
//!         }
//!     }
//! }
//!
//! fn main() {
//!     let parser = parse::Brainfuck::default();
//!     let src = "--[>--->->->++>-<<<<<-------]>--.>---------.>--..+++.>----.>+++++++++.<<.+++.------.<-.>>+";
//!     let instrs = parser.parse(src).unwrap();
//!     println!("{:?}", instrs);
//! }
//! ```
#![warn(missing_docs)]
#![allow(clippy::needless_doctest_main)]

pub mod effects;
pub mod lexer;
pub mod memo;
pub mod parser;

pub use parse_it_macros::parse_it;

pub use crate::{
    effects::{
        CloneState, DeferredState, JournalState, RecognitionState, SimpleState, TransactionalState,
        TruncateState,
    },
    lexer::{CharLexer, Cursor, LexError, LexErrorKind, LexerInput, LexerState, Span},
    memo::{left_rec, memorize, Memo},
    parser::{
        Checkpoint, DependencyRange, Diagnostic, Error, ErrorKind, Expected, Failure, GreenNode,
        IntoDiagnostic, Label, ParseReport, ParserState, Prefix, Repair, ResourceLimits, Severity,
        SourceLocation, Spanned, SyntaxElement, SyntaxToken, SyntaxTokenKind, SyntaxTree,
        TokenIndex,
    },
};

/// The input session passed to a handwritten grammar fragment.
pub type ParseInput<'src, L = CharLexer> = ParserState<'src, L>;

/// A lexer that reads forward through one source session.
pub trait LexIt {
    /// The token type, which may borrow from the source.
    type Token<'src>;

    /// Create a fresh lexer instance.
    fn new() -> Self;

    /// Produce the next token or report a lexical failure.
    ///
    /// A recoverable error may leave the input at the first invalid character
    /// or advance it over the invalid token. An unrecoverable error ends lexing.
    fn try_next<'src>(
        &mut self,
        input: &mut LexerInput<'src>,
    ) -> Result<Option<Self::Token<'src>>, LexError>;

    /// Read a token and discard any lexical error.
    fn next<'src>(&mut self, input: &mut LexerInput<'src>) -> Option<Self::Token<'src>> {
        self.try_next(input).ok().flatten()
    }
}

/// A parser.
pub trait ParseIt {
    /// The lexer type.
    type Lexer: LexIt;
    /// The parser output, which can borrow from the source.
    ///
    /// The output lifetime is tied to the source.
    ///
    /// ```compile_fail,E0597
    /// use parse_it::{parse_it, ParseIt};
    /// parse_it! {
    ///     #[parser]
    ///     mod grammar {
    ///         type Lexer = parse_it::CharLexer;
    ///         pub Word -> &'src str { @"a" => self, }
    ///     }
    /// }
    /// let value;
    /// {
    ///     let source = String::from("a");
    ///     value = grammar::Word::default().parse(&source).unwrap();
    /// }
    /// println!("{value}");
    /// ```
    type Output<'src>;

    /// Parse from an existing input session.
    fn parse_stream<'src>(
        &self,
        state: &mut ParserState<'src, Self::Lexer>,
    ) -> Result<Self::Output<'src>, Error>;

    /// Parse a complete token stream, accepting trailing trivia skipped by the lexer.
    fn parse<'src>(&self, input: &'src str) -> Result<Self::Output<'src>, Error> {
        let mut state = ParserState::new(input);
        let output = self.parse_stream(&mut state)?;
        state.require_end()?;
        Ok(output)
    }

    /// Recognize a complete token stream.
    ///
    /// Generated parsers skip actions used only to construct the output.
    /// Predicates and fallible actions still run where they affect recognition.
    fn check(&self, input: &str) -> Result<(), Error> {
        self.parse(input).map(|_| ())
    }

    /// An alias for [`Self::parse`].
    fn parse_complete<'src>(&self, input: &'src str) -> Result<Self::Output<'src>, Error> {
        self.parse(input)
    }

    /// Parse a prefix and return its output and consumed UTF-8 byte range.
    fn parse_prefix<'src>(&self, input: &'src str) -> Result<Prefix<Self::Output<'src>>, Error> {
        let mut state = ParserState::new(input);
        let output = self.parse_stream(&mut state)?;
        Ok(Prefix {
            output,
            consumed: Span {
                start: 0,
                end: state.offset(),
            },
        })
    }

    /// Build a lossless concrete syntax tree, using recovery when available.
    ///
    /// The first pass uses the strict grammar. The result retains the source
    /// text and any diagnostics even if neither pass reached the end.
    fn parse_syntax<'src>(&self, source: &'src str) -> SyntaxTree<'src> {
        let input = ParserState::new(source);
        input.syntax_to_end(|state| self.parse_stream(state).map_err(Failure::from))
    }

    /// Parse the complete input, enabling grammar recovery points after a strict failure.
    ///
    /// Semantic actions can run speculatively and may run again during recovery.
    fn parse_recovering<'src>(&self, input: &'src str) -> ParseReport<Self::Output<'src>> {
        let mut state = ParserState::new(input);
        let mut strict = state.fork();
        let result = self
            .parse_stream(&mut strict)
            .and_then(|output| strict.require_end().map(|()| output));
        match result {
            Ok(output) => {
                return ParseReport {
                    output: Some(output),
                    errors: Vec::new(),
                }
            }
            Err(error) if !error.can_synchronize() => {
                return ParseReport {
                    output: None,
                    errors: vec![error],
                };
            }
            Err(_) => {}
        }

        state.enable_recovery();
        let result = self
            .parse_stream(&mut state)
            .and_then(|output| state.require_end().map(|()| output));
        let mut errors = state.take_effects().recovered;
        let output = match result {
            Ok(output) => Some(output),
            Err(error) => {
                errors.push(error);
                None
            }
        };
        ParseReport { output, errors }
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! identity {
    ($expr:expr) => {
        $expr
    };
}
