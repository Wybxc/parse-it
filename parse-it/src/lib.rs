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

pub mod lexer;
pub mod memo;
pub mod parser;

pub use parse_it_macros::parse_it;

pub use crate::{
    lexer::{CharLexer, Cursor, LexError, LexerState},
    memo::{left_rec, memorize, Memo},
    parser::{Error, ParserState},
};

/// A lexer.
pub trait LexIt {
    /// The token type.
    type Token<'a>;

    /// Create a new lexer instance.
    fn new() -> Self;

    /// Get the next token from the lexer.
    fn next<'a>(&self, lexbuf: &mut LexerState<'a>) -> Option<Self::Token<'a>>;

    /// Get the next token, distinguishing a lexing error from the end of the stream.
    ///
    /// The default adapter treats `None` as an error if source bytes remain
    /// after calling [`Self::next`]. Lexers can override this method to report
    /// errors at EOF or to end a token stream deliberately before EOF.
    fn try_next<'a>(
        &self,
        lexbuf: &mut LexerState<'a>,
    ) -> Result<Option<Self::Token<'a>>, LexError> {
        let token = self.next(lexbuf);
        if token.is_none() && !lexbuf.is_empty() {
            Err(lexbuf.error())
        } else {
            Ok(token)
        }
    }
}

/// A parser.
pub trait ParseIt {
    /// The lexer type.
    type Lexer: LexIt + Clone;
    /// The parser output type.
    type Output;

    /// Parse from a [`ParserState`].
    fn parse_stream<'a>(
        &self,
        state: &mut ParserState<'a, Self::Lexer>,
    ) -> Result<Self::Output, Error>;

    /// Parse from the start of a string. A successful match may leave input
    /// unconsumed. Use [`Self::parse_stream`] and [`ParserState::is_empty`] to
    /// inspect whether any source bytes remain.
    fn parse(&self, input: &str) -> Result<Self::Output, Error> {
        let mut state = ParserState::new(input);
        self.parse_stream(&mut state)
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! identity {
    ($expr:expr) => {
        $expr
    };
}
