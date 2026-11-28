//! Basic definitions for working with the parser.
//!
//! If you're looking for a convenient way to parse data, you don't need to dive into
//! the details of the parser. The [`ParseIt::parse`] method abstracts away all the
//! complexity, making it easy to use.
//!
//! However, if you're interested in learning more about how the parser works under the
//! hood, you can refer to the [`ParserState`] documentation.
//!
//! [`ParseIt::parse`]: crate::ParseIt::parse

mod error;

use std::{cell::RefCell, rc::Rc};

pub use self::error::{Error, ErrorKind, Expected};

use crate::{
    lexer::{Cursor, LexerState, Span, TryConvert},
    LexIt,
};

/// A successful prefix parse and the source bytes it consumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix<T> {
    /// The parsed value.
    pub output: T,
    /// The byte range consumed from the start of the input.
    pub consumed: Span,
}

/// The result of parsing with recovery enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseReport<T> {
    /// The parsed value, including any placeholders, if the parser reached the end of input.
    pub output: Option<T>,
    /// Errors from committed repairs, followed by a fatal error if parsing could not finish.
    pub errors: Vec<Error>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ParseEffects {
    pub(crate) farthest: Option<Error>,
    pub(crate) recovered: Vec<Error>,
}

impl ParseEffects {
    pub(crate) fn note(&mut self, error: Error) {
        self.farthest = Some(match self.farthest.take() {
            Some(previous) => previous.merge(error),
            None => error,
        });
    }
}

/// The inner state of a parser.
///
/// `ParserState` is a cursor over the lexer and keeps track of the current position
/// in the source code. It is used to drive the parsing process.
///
/// # Writing a Parser
///
/// A parser takes a mutable reference to the state and returns the parsed result or an error.
///
/// Use [`ParserState::parse_with`] to read a token from the lexer and advance
/// the state by one token.
///
/// ```
/// # use parse_it::*;
/// fn parse_abc(state: &mut ParserState<CharLexer>) -> Result<char, Error> {
///     state.parse_char('a')?;
///     state.parse_char('b')?;
///     state.parse_char('c')?;
///     Ok('c')
/// }
///
/// let mut state = ParserState::new("abc");
/// parse_abc(&mut state).unwrap();
/// assert!(state.is_empty());
/// ```
///
/// # Speculative Parsing
///
/// `ParserState` allows you to create a fork of the current state via the
/// [`fork`](ParserState::fork) method, and join it back to the original state
/// later via the [`advance_to`](ParserState::advance_to) method. This is useful
/// for speculative parsing.
///
/// It's important to note that `ParserState` can only move forward and not
/// backward. When joining a fork back to the original state, it must be
/// ensured that the fork is at a position beyond or equal to the original
/// state.
///
/// ```
/// # use parse_it::*;
/// fn parse_option(
///     state: &mut ParserState<CharLexer>,
///     parser: impl Fn(&mut ParserState<CharLexer>) -> Result<char, Error>
/// ) -> Result<Option<char>, Error> {
///     let fork = &mut state.fork();
///     match parser(fork) {
///         Ok(c) => {
///             state.advance_to(fork);
///             Ok(Some(c))
///         }
///         Err(_) => Ok(None),
///     }
/// }
///
/// let mut state = ParserState::new("aaa");
/// assert_eq!(parse_option(&mut state, |state| state.parse_char('a')).unwrap(), Some('a'));
/// assert_eq!(parse_option(&mut state, |state| state.parse_char('b')).unwrap(), None);
/// ```
pub struct ParserState<'a, L> {
    lexer: L,
    lexbuf: LexerState<'a>,
    stack: Rc<RefCell<Vec<(&'static str, usize)>>>,
    effects: ParseEffects,
    recovering: bool,
}

impl<'a, L: LexIt + Clone> ParserState<'a, L> {
    /// Create a new parser state from the given lexer.
    pub fn new(input: &'a str) -> Self {
        Self {
            lexer: L::new(),
            lexbuf: LexerState::new(input),
            stack: Rc::new(RefCell::new(Vec::new())),
            effects: ParseEffects::default(),
            recovering: false,
        }
    }

    /// Get the current parsing position.
    pub fn cursor(&self) -> Cursor {
        self.lexbuf.cursor()
    }

    /// The byte offset at which the next token can be read.
    pub fn offset(&self) -> usize {
        self.cursor().offset()
    }

    /// Read the next token and try to convert it to a value.
    pub fn parse_with<T>(
        &mut self,
        matches: impl FnOnce(L::Token<'a>) -> Option<T>,
    ) -> Result<T, Error> {
        self.parse_token(|| None, |token, _| matches(token))
    }

    #[doc(hidden)]
    pub fn parse_pattern<T>(
        &mut self,
        pattern: &'static str,
        matches: impl FnOnce(L::Token<'a>) -> Option<T>,
    ) -> Result<T, Error> {
        self.parse_token(
            || Some(Expected::Pattern(pattern)),
            |token, _| matches(token),
        )
    }

    /// Parse a token that can be converted to the given type.
    ///
    /// The `<T>` grammar terminal uses this method and converts the token
    /// with [`TryConvert<T>`].
    pub fn parse_type<T>(&mut self) -> Result<T, Error>
    where
        L::Token<'a>: TryConvert<T>,
    {
        self.parse_token(
            || Some(Expected::Type(std::any::type_name::<T>())),
            |token, _| token.try_convert(),
        )
    }

    /// Parse a token that exactly matches the given character.
    pub fn parse_char(&mut self, ch: char) -> Result<char, Error> {
        self.parse_token(
            || Some(Expected::Char(ch)),
            |_, lexeme| (lexeme.len() == ch.len_utf8() && lexeme.starts_with(ch)).then_some(ch),
        )
    }

    /// Parse a token that exactly matches the given string.
    pub fn parse_str(&mut self, literal: &str) -> Result<&'a str, Error> {
        self.parse_token(
            || Some(Expected::Literal(literal.to_owned())),
            |_, lexeme| (lexeme == literal).then_some(lexeme),
        )
    }

    fn parse_token<T>(
        &mut self,
        expected: impl FnOnce() -> Option<Expected>,
        matches: impl FnOnce(L::Token<'a>, &'a str) -> Option<T>,
    ) -> Result<T, Error> {
        match self.lexer.try_next(&mut self.lexbuf)? {
            Some(token) => matches(token, self.lexbuf.lexeme())
                .ok_or_else(|| Error::unexpected(self.lexbuf.span(), expected())),
            None => Err(Error::eof(self.offset(), expected())),
        }
    }

    /// Report a custom error at the current byte offset.
    pub fn error(&self) -> Error {
        let offset = self.offset();
        Error::new(Span {
            start: offset,
            end: offset,
        })
    }

    /// Whether the parser is at the end of the input.
    pub fn is_empty(&self) -> bool {
        self.lexbuf.is_empty()
    }

    /// Advance the state to the given state.
    ///
    /// # Panics
    /// Panics if the given state is before the current state.
    pub fn advance_to(&mut self, other: &Self) {
        let start = self.offset();
        self.advance_to_cursor(other.cursor());
        if let Some(error) = &other.effects.farthest {
            self.note(error.clone());
        }
        self.effects.recovered.extend(
            other
                .effects
                .recovered
                .iter()
                .filter(|error| error.skipped().is_some_and(|span| span.end > start))
                .cloned(),
        );
    }

    /// Advance the state to the given position.
    ///
    /// # Panics
    /// Panics if the given position is before the current position.
    pub fn advance_to_cursor(&mut self, cursor: Cursor) {
        assert!(cursor >= self.lexbuf.cursor(), "you cannot rewind");
        self.lexbuf.advance_to_cursor(cursor);
    }

    /// Create a fork of the current state for speculative parsing.
    pub fn fork(&self) -> Self {
        Self {
            lexer: self.lexer.clone(),
            lexbuf: self.lexbuf.clone(),
            stack: self.stack.clone(),
            effects: ParseEffects::default(),
            recovering: self.recovering,
        }
    }

    pub(crate) fn enable_recovery(&mut self) {
        self.recovering = true;
    }

    pub(crate) fn is_recovering(&self) -> bool {
        self.recovering
    }

    pub(crate) fn take_effects(&mut self) -> ParseEffects {
        std::mem::take(&mut self.effects)
    }

    pub(crate) fn apply(&mut self, end: Cursor, effects: ParseEffects) {
        self.advance_to_cursor(end);
        if let Some(error) = effects.farthest {
            self.note(error);
        }
        self.effects.recovered.extend(effects.recovered);
    }

    pub(crate) fn require_end(&mut self) -> Result<(), Error> {
        let mut fork = self.fork();
        let result = match fork.lexer.try_next(&mut fork.lexbuf) {
            Ok(None) => Ok(()),
            // EOF markers can be zero-width and remain available after matching one.
            Ok(Some(_)) if fork.is_empty() && fork.lexbuf.lexeme().is_empty() => Ok(()),
            Ok(Some(_)) => Err(Error::unexpected(
                fork.lexbuf.span(),
                Some(Expected::EndOfInput),
            )),
            Err(error) => Err(error.into()),
        };
        result.map_err(|error| self.take_error(error))
    }

    pub(crate) fn take_error(&mut self, error: Error) -> Error {
        match self.effects.farthest.take() {
            Some(farthest) => farthest.merge(error),
            None => error,
        }
    }

    #[doc(hidden)]
    pub fn note(&mut self, error: Error) {
        self.effects.note(error);
    }

    #[doc(hidden)]
    pub fn attempt<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut fork = self.fork();
        match parser(&mut fork) {
            Ok(value) => {
                self.apply(fork.cursor(), fork.effects);
                Ok(value)
            }
            Err(error) => Err(fork.take_error(error)),
        }
    }

    #[doc(hidden)]
    pub fn optional<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        match self.attempt(parser) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                self.note(error);
                Ok(None)
            }
        }
    }

    #[doc(hidden)]
    pub fn repeat<T>(
        &mut self,
        minimum: usize,
        mut parser: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let mut values = Vec::new();
        loop {
            let mut fork = self.fork();
            match parser(&mut fork) {
                Ok(value) if fork.offset() > self.offset() => {
                    self.apply(fork.cursor(), fork.effects);
                    values.push(value);
                }
                Ok(_) => {
                    if let Some(error) = fork.effects.farthest {
                        self.note(error);
                    }
                    break;
                }
                Err(error) => {
                    let error = fork.take_error(error);
                    if values.len() < minimum {
                        return Err(error);
                    }
                    self.note(error);
                    break;
                }
            }
        }
        if values.len() < minimum {
            Err(self.error())
        } else {
            Ok(values)
        }
    }

    #[doc(hidden)]
    pub fn look_ahead<T>(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<(), Error> {
        let mut fork = self.fork();
        fork.recovering = false;
        parser(&mut fork)
            .map(|_| ())
            .map_err(|error| fork.take_error(error))
    }

    #[doc(hidden)]
    pub fn look_ahead_not<T>(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<(), Error> {
        let mut fork = self.fork();
        fork.recovering = false;
        match parser(&mut fork) {
            Ok(_) => {
                let mut at_start = self.fork();
                let expected = Some(Expected::NegativeLookahead);
                let error = match at_start.lexer.try_next(&mut at_start.lexbuf) {
                    Ok(Some(_)) => Error::unexpected(at_start.lexbuf.span(), expected),
                    Ok(None) => Error::eof(at_start.offset(), expected),
                    Err(error) => error.into(),
                };
                Err(error)
            }
            Err(error) => {
                let error = fork.take_error(error);
                if error.kind() == ErrorKind::Lexical {
                    Err(error)
                } else {
                    Ok(())
                }
            }
        }
    }

    #[doc(hidden)]
    pub fn recover_until(
        &mut self,
        error: Error,
        until: &[&str],
        before: &[&str],
    ) -> Result<(), Error> {
        let mut fork = self.fork();
        let mut skipped_input = false;
        let end = loop {
            let start = fork.cursor();
            match fork.lexer.try_next(&mut fork.lexbuf) {
                Ok(Some(_)) if before.contains(&fork.lexbuf.lexeme()) => break start,
                Ok(Some(_))
                    if !fork.lexbuf.lexeme().is_empty() && fork.offset() > start.offset() =>
                {
                    skipped_input = true;
                    if fork.lexbuf.span().start >= error.span.start
                        && until.contains(&fork.lexbuf.lexeme())
                    {
                        break fork.cursor();
                    }
                }
                Ok(None) => break fork.cursor(),
                Ok(Some(_)) => {
                    if fork.lexbuf.bump().is_none() {
                        break fork.cursor();
                    }
                    skipped_input = true;
                }
                Err(lexical) => {
                    // Generated lexers leave their cursor at the invalid character.
                    // A custom lexer may already have consumed it.
                    if (fork.offset() <= lexical.span.start || fork.offset() == start.offset())
                        && fork.lexbuf.bump().is_none()
                    {
                        skipped_input |= fork.offset() > start.offset();
                        break fork.cursor();
                    }
                    skipped_input = true;
                }
            }
        };
        if !skipped_input || end.offset() <= self.offset() {
            return Err(error);
        }

        let skipped = Span {
            start: self.offset(),
            end: end.offset(),
        };
        self.advance_to_cursor(end);
        self.effects.recovered.push(error.with_skipped(skipped));
        Ok(())
    }

    /// Push the given name onto the stack (for debugging purposes).
    pub fn push(&self, name: &'static str) {
        self.stack.borrow_mut().push((name, self.lexbuf.span().end));
    }

    /// Pop the last name from the stack (for debugging purposes).
    pub fn pop(&self) {
        self.stack.borrow_mut().pop();
    }

    /// Get the current stack (for debugging purposes).
    pub fn debug(&self) -> String {
        format!("{:?}", self.stack.borrow())
    }
}
