//! Lexing and source positions.

mod matcher;

use std::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
};

use regex_automata::{Anchored, Input, PatternID};

use matcher::LexerMemo;
pub(crate) use matcher::Observation;
pub use matcher::{AlignedDfa, RuleMatcher};
pub use regex_automata::meta::Regex;

use crate::LexIt;

/// A UTF-8 byte range in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    /// The start of the span, inclusive.
    pub start: usize,
    /// The end of the span, exclusive.
    pub end: usize,
}

impl Span {
    /// Construct an empty span at a byte offset.
    pub fn empty(offset: usize) -> Self {
        Self {
            start: offset,
            end: offset,
        }
    }
}

/// Why a lexer could not produce a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LexErrorKind {
    /// No rule recognizes the next character.
    UnexpectedCharacter,
    /// EOF was reached inside a token.
    UnterminatedToken,
    /// An escape sequence is invalid.
    InvalidEscape,
    /// A matched literal is invalid.
    InvalidLiteral,
    /// The lexer could not make progress.
    NoProgress,
    /// A user-defined lexical error.
    Custom,
    /// The nested lexer depth limit was exhausted.
    ResourceLimit,
}

/// An error encountered while scanning one token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    /// The type of lexical failure.
    pub kind: LexErrorKind,
    /// The UTF-8 byte range at which lexing failed.
    pub span: Span,
    /// Additional detail supplied by the lexer.
    pub message: Option<String>,
    recoverable: bool,
}

impl LexError {
    /// Construct a lexical diagnostic. A no-progress error ends the token stream.
    pub fn new(kind: LexErrorKind, span: Span) -> Self {
        Self {
            kind,
            span,
            message: None,
            recoverable: !matches!(kind, LexErrorKind::NoProgress | LexErrorKind::ResourceLimit),
        }
    }

    /// Attach a message to this failure.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Mark that lexing cannot resume after this failure.
    pub fn unrecoverable(mut self) -> Self {
        self.recoverable = false;
        self
    }

    /// Whether a recovery rule can skip this error and resume lexing.
    pub fn is_recoverable(&self) -> bool {
        self.recoverable
    }
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lexical error at bytes {}..{}",
            self.span.start, self.span.end
        )?;
        if let Some(message) = &self.message {
            write!(f, " ({message})")?;
        }
        Ok(())
    }
}

impl std::error::Error for LexError {}

/// Convert a borrowed token into an owned value or a value borrowed from the source.
///
/// Implement this trait on the token type for explicit ownership conversions.
pub trait TryConvert<T> {
    /// Try to convert the value to the target type.
    fn try_convert(&self) -> Option<T>;
}

impl<T: Copy> TryConvert<T> for T {
    fn try_convert(&self) -> Option<T> {
        Some(*self)
    }
}

/// A lexer checkpoint tied to its source session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cursor {
    session: usize,
    cursor: usize,
    start: usize,
}

impl Cursor {
    /// The byte offset at which the next token can be read.
    pub fn offset(self) -> usize {
        self.cursor
    }
}

/// Source and current byte position for a lexer invocation.
pub struct LexerState<'src> {
    start: usize,
    cursor: usize,
    input: &'src str,
    id: usize,
    sublexer_depth: usize,
    memo: LexerMemo,
    cache: Option<crate::parser::incremental::SharedCache>,
    inspecting: std::cell::Cell<Option<usize>>,
}

impl Clone for LexerState<'_> {
    fn clone(&self) -> Self {
        Self {
            start: self.start,
            cursor: self.cursor,
            input: self.input,
            id: self.id,
            sublexer_depth: self.sublexer_depth,
            memo: LexerMemo::default(),
            cache: self.cache.clone(),
            inspecting: self.inspecting.clone(),
        }
    }
}

/// The source input passed to a lexer.
pub type LexerInput<'src> = LexerState<'src>;

impl<'src> LexerState<'src> {
    /// Create a lexer input at the start of the source.
    pub fn new(input: &'src str) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let mut observed = NEXT_ID.load(Ordering::Relaxed);
        let id = loop {
            let next = observed
                .checked_add(1)
                .expect("exhausted source session identities");
            match NEXT_ID.compare_exchange_weak(
                observed,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(id) => break id,
                Err(current) => observed = current,
            }
        };
        Self {
            start: 0,
            cursor: 0,
            input,
            id,
            sublexer_depth: 0,
            memo: LexerMemo::default(),
            cache: None,
            inspecting: std::cell::Cell::new(None),
        }
    }

    pub(crate) fn set_syntax_cache(&mut self, cache: crate::parser::incremental::SharedCache) {
        self.cache = Some(cache);
    }

    pub(crate) fn syntax_cache(&self) -> Option<crate::parser::incremental::SharedCache> {
        self.cache.clone()
    }

    pub(crate) fn begin_event(&self) {
        if self.cache.is_some() {
            self.inspecting.set(Some(self.cursor));
        }
    }

    pub(crate) fn finish_event(&self) {
        if let (Some(cache), Some(inspected)) = (&self.cache, self.inspecting.take()) {
            cache.borrow_mut().record_event(inspected.max(self.cursor));
        }
    }

    fn inspected(&self, end: usize) {
        if let Some(previous) = self.inspecting.get() {
            self.inspecting.set(Some(previous.max(end)));
        }
    }

    pub(crate) fn id(&self) -> usize {
        self.id
    }

    /// The original source text.
    pub fn source(&self) -> &'src str {
        // Handwritten scans can inspect arbitrary portions of this borrowed slice.
        self.inspected(self.input.len() + 1);
        self.input
    }

    /// Run an anchored lexer regex at the current position.
    pub fn run(&mut self, regex: &Regex) -> Option<PatternID> {
        self.inspected(self.input.len() + 1);
        let input = Input::new(self.input)
            .range(self.cursor..)
            .anchored(Anchored::Yes);
        let end = regex.search_half(&input)?;
        self.start = self.cursor;
        self.cursor = end.offset();
        Some(end.pattern())
    }

    #[doc(hidden)]
    pub fn sublexer<T>(
        &mut self,
        call: impl FnOnce(&mut Self) -> Result<T, LexError>,
    ) -> Result<T, LexError> {
        if self.sublexer_depth >= 128 {
            return Err(
                LexError::new(LexErrorKind::ResourceLimit, Span::empty(self.cursor))
                    .with_message("nested lexer depth limit exceeded"),
            );
        }
        self.sublexer_depth += 1;
        let result = call(self);
        self.sublexer_depth -= 1;
        result
    }

    #[doc(hidden)]
    pub fn run_rules(&mut self, matcher: &RuleMatcher) -> Option<PatternID> {
        let cached = self.cache.as_ref().and_then(|cache| {
            cache
                .borrow_mut()
                .match_at(matcher.id(), self.cursor, self.id)
        });
        let observation = cached.unwrap_or_else(|| {
            let result = matcher.search(self.input, self.cursor, &mut self.memo);
            if let Some(cache) = &self.cache {
                cache
                    .borrow_mut()
                    .record_match(matcher.id(), self.cursor, self.id, result);
            }
            result
        });
        self.inspected(observation.inspected);
        let (pattern, end) = observation.selected?;
        self.start = self.cursor;
        self.cursor = end;
        Some(pattern)
    }

    /// The raw source text covered by the current token.
    pub fn lexeme(&self) -> &'src str {
        &self.input[self.start..self.cursor]
    }

    /// Save a checkpoint for this input session.
    pub fn cursor(&self) -> Cursor {
        Cursor {
            session: self.id,
            start: self.start,
            cursor: self.cursor,
        }
    }

    /// The byte offset from which the lexer will read next.
    pub fn offset(&self) -> usize {
        self.cursor
    }

    /// The range of the current token.
    pub fn span(&self) -> Span {
        Span {
            start: self.start,
            end: self.cursor,
        }
    }

    /// Whether the lexer has reached the end of the source bytes.
    pub fn is_empty(&self) -> bool {
        self.inspected(self.cursor + 1);
        self.cursor == self.input.len()
    }

    /// Report the next unmatched character or an unfinished token at EOF.
    pub fn error(&self) -> LexError {
        if self.is_empty() {
            LexError::new(LexErrorKind::UnterminatedToken, Span::empty(self.cursor))
        } else {
            let width = self.input[self.cursor..].chars().next().unwrap().len_utf8();
            self.inspected(self.cursor + width);
            LexError::new(
                LexErrorKind::UnexpectedCharacter,
                Span {
                    start: self.cursor,
                    end: self.cursor + width,
                },
            )
        }
    }

    /// Read one UTF-8 character and set the current lexeme to its byte range.
    pub fn bump(&mut self) -> Option<char> {
        let Some(ch) = self.input[self.cursor..].chars().next() else {
            self.inspected(self.cursor + 1);
            return None;
        };
        self.inspected(self.cursor + ch.len_utf8());
        self.start = self.cursor;
        self.cursor += ch.len_utf8();
        Some(ch)
    }

    /// Set the current lexeme to an empty range for a virtual token.
    pub fn virtual_token(&mut self) {
        self.start = self.cursor;
    }

    #[doc(hidden)]
    pub fn finish_token(&mut self, start: usize) {
        assert!(start <= self.cursor && self.input.is_char_boundary(start));
        self.start = start;
    }

    /// Restore a checkpoint saved by the same input session.
    ///
    /// # Panics
    /// Panics if the checkpoint was created by another input session.
    pub fn advance_to_cursor(&mut self, cursor: Cursor) {
        assert_eq!(
            self.id, cursor.session,
            "lexer checkpoint belongs to another input"
        );
        self.start = cursor.start;
        self.cursor = cursor.cursor;
    }
}

/// A stack of typed lexer modes. The initial mode is always available.
#[derive(Debug, Clone)]
pub struct ModeStack<M> {
    initial: M,
    nested: Vec<M>,
}

impl<M> ModeStack<M> {
    /// Create a stack in the initial mode.
    pub fn new(initial: M) -> Self {
        Self {
            initial,
            nested: Vec::new(),
        }
    }

    /// The currently active mode.
    pub fn current(&self) -> &M {
        self.nested.last().unwrap_or(&self.initial)
    }

    /// Enter a nested mode.
    pub fn push(&mut self, mode: M) {
        self.nested.push(mode);
    }

    /// Leave a nested mode and return it, when one is active.
    pub fn pop(&mut self) -> Option<M> {
        self.nested.pop()
    }
}

/// A lexer that emits one token per Unicode scalar value.
#[derive(Clone)]
pub struct CharLexer;

impl LexIt for CharLexer {
    type Token<'src> = char;
    const REPLAYABLE: bool = true;
    const RELOCATABLE_CHAR_EVENTS: bool = true;

    fn new() -> Self {
        Self
    }

    fn try_next<'src>(
        &mut self,
        input: &mut LexerState<'src>,
    ) -> Result<Option<Self::Token<'src>>, LexError> {
        Ok(input.bump())
    }
}
