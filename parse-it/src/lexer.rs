//! Lexing for the parser.

use std::{fmt, hash::Hash, rc::Rc};

use regex_automata::{Anchored, Input, PatternID};

pub use regex_automata::meta::Regex;

use crate::{LexIt, Memo};

/// A span in the source code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The start of the span, inclusive
    pub start: usize,
    /// The end of the span, exclusive
    pub end: usize,
}

/// A lexer failed to recognize the next token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexError {
    /// The byte range at which lexing failed.
    pub span: Span,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lexical error at bytes {}..{}",
            self.span.start, self.span.end
        )
    }
}

impl std::error::Error for LexError {}

/// A trait for types that can be converted to another type.
pub trait TryConvert<T> {
    /// Try to convert the value to the target type.
    fn try_convert(&self) -> Option<T>;
}

impl<T: Copy> TryConvert<T> for T {
    fn try_convert(&self) -> Option<T> {
        Some(*self)
    }
}

/// Cursor position in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cursor {
    cursor: usize,
    start: usize,
}

impl Cursor {
    /// The byte offset at which the next token can be read.
    pub fn offset(self) -> usize {
        self.cursor
    }
}

/// The position and source of a lexer invocation.
#[derive(Clone)]
pub struct LexerState<'a> {
    start: usize,
    cursor: usize,
    input: &'a str,
    memo: Rc<Memo<Cursor, (PatternID, *const Regex)>>,
}

impl<'a> LexerState<'a> {
    /// Create a new lexer state.
    pub fn new(input: &'a str) -> Self {
        Self {
            start: 0,
            cursor: 0,
            input,
            memo: Default::default(),
        }
    }

    /// Run the lexer against the given regex.
    pub fn run(&mut self, regex: &Regex) -> Option<PatternID> {
        let cursor = self.cursor();
        if let Some(((pattern, re), end)) = self.memo.get(&cursor) {
            if std::ptr::addr_eq(re, regex) {
                self.advance_to_cursor(end);
                return Some(pattern);
            }
        }
        let input = Input::new(self.input)
            .range(self.cursor..)
            .anchored(Anchored::Yes);
        let end = regex.search_half(&input)?;
        self.start = self.cursor;
        self.cursor = end.offset();
        let pattern = end.pattern();

        self.memo.insert(cursor, ((pattern, regex), self.cursor()));
        Some(pattern)
    }

    /// Get the lexeme of the current token.
    pub fn lexeme(&self) -> &'a str {
        &self.input[self.start..self.cursor]
    }

    /// Get the current cursor position.
    pub fn cursor(&self) -> Cursor {
        Cursor {
            start: self.start,
            cursor: self.cursor,
        }
    }

    /// Get the span of the current token.
    pub fn span(&self) -> Span {
        Span {
            start: self.start,
            end: self.cursor,
        }
    }

    /// Check if the lexer is at the end of the input.
    pub fn is_empty(&self) -> bool {
        self.cursor >= self.input.len()
    }

    /// Report a failure at the current input offset.
    ///
    /// The span covers the next UTF-8 character, or is empty at the end of input.
    pub fn error(&self) -> LexError {
        let start = self.cursor.min(self.input.len());
        let end = start + self.input[start..].chars().next().map_or(0, char::len_utf8);
        LexError {
            span: Span { start, end },
        }
    }

    pub(crate) fn bump(&mut self) -> Option<char> {
        let ch = self.input[self.cursor..].chars().next()?;
        self.start = self.cursor;
        self.cursor += ch.len_utf8();
        Some(ch)
    }

    #[doc(hidden)]
    pub fn finish_token(&mut self, start: usize) {
        debug_assert!(start <= self.cursor && self.input.is_char_boundary(start));
        self.start = start;
    }

    /// Advance the lexer to the given cursor position.
    pub fn advance_to_cursor(&mut self, cursor: Cursor) {
        self.start = cursor.start;
        self.cursor = cursor.cursor;
    }
}

/// A lexer for a single character.
#[derive(Clone)]
pub struct CharLexer;

impl LexIt for CharLexer {
    type Token<'a> = char;

    fn new() -> Self {
        Self
    }

    fn next<'a>(&self, lexbuf: &mut LexerState<'a>) -> Option<Self::Token<'a>> {
        lexbuf.bump()
    }
}
