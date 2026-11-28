use std::fmt;

use crate::lexer::{LexError, Span};

/// What a parser expected at the point where it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Expected {
    /// A token with the given single-character lexeme.
    Char(char),
    /// A token with the given lexeme.
    Literal(String),
    /// A token matching a Rust pattern from the grammar.
    Pattern(&'static str),
    /// A token convertible to the given Rust type.
    Type(&'static str),
    /// The end of the token stream.
    EndOfInput,
    /// A grammar expression was required to fail its lookahead.
    NegativeLookahead,
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(ch) => write!(f, "{ch:?}"),
            Self::Literal(literal) => write!(f, "{literal:?}"),
            Self::Pattern(pattern) => write!(f, "token matching {pattern}"),
            Self::Type(ty) => write!(f, "token of type {ty}"),
            Self::EndOfInput => f.write_str("end of input"),
            Self::NegativeLookahead => f.write_str("negative lookahead to succeed"),
        }
    }
}

/// Why parsing failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A token was present but did not match the grammar.
    UnexpectedToken,
    /// The parser needed a token after the lexer reached the end of the stream.
    UnexpectedEof,
    /// The lexer could not recognize a token.
    Lexical,
    /// A custom parser reported a failure without additional details.
    Other,
}

/// An error that occurred during parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The UTF-8 byte range in the source where parsing failed.
    pub span: Span,
    kind: ErrorKind,
    expected: Vec<Expected>,
    skipped: Option<Span>,
}

impl Error {
    /// Create a custom parser error at the given span.
    pub fn new(span: Span) -> Self {
        Self::at(span, ErrorKind::Other, None)
    }

    /// Get the kind of failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Get the distinct expectations at the failure position, in the order encountered.
    pub fn expected(&self) -> &[Expected] {
        &self.expected
    }

    /// Get the unexpected token or invalid bytes from the original source.
    pub fn found<'a>(&self, source: &'a str) -> Option<&'a str> {
        match self.kind {
            ErrorKind::UnexpectedToken => source.get(self.span.start..self.span.end),
            ErrorKind::Lexical if self.span.start < self.span.end => {
                source.get(self.span.start..self.span.end)
            }
            _ => None,
        }
    }

    /// Get the source range discarded by a successful recovery, if any.
    pub fn skipped(&self) -> Option<Span> {
        self.skipped
    }

    pub(super) fn unexpected(span: Span, expected: Option<Expected>) -> Self {
        Self::at(span, ErrorKind::UnexpectedToken, expected)
    }

    pub(super) fn eof(offset: usize, expected: Option<Expected>) -> Self {
        Self::at(
            Span {
                start: offset,
                end: offset,
            },
            ErrorKind::UnexpectedEof,
            expected,
        )
    }

    fn at(span: Span, kind: ErrorKind, expected: Option<Expected>) -> Self {
        Self {
            span,
            kind,
            expected: expected.into_iter().collect(),
            skipped: None,
        }
    }

    pub(super) fn with_skipped(mut self, span: Span) -> Self {
        self.skipped = Some(span);
        self
    }

    pub(super) fn merge(mut self, other: Self) -> Self {
        let rank = |error: &Self| {
            let kind = match error.kind {
                ErrorKind::Other => 0,
                ErrorKind::UnexpectedEof => 1,
                ErrorKind::UnexpectedToken => 2,
                ErrorKind::Lexical => 3,
            };
            (error.span.start, kind, error.span.end)
        };
        match rank(&self).cmp(&rank(&other)) {
            std::cmp::Ordering::Less => return other,
            std::cmp::Ordering::Greater => return self,
            std::cmp::Ordering::Equal => {}
        }
        for expected in other.expected {
            if !self.expected.contains(&expected) {
                self.expected.push(expected);
            }
        }
        self
    }
}

impl From<LexError> for Error {
    fn from(error: LexError) -> Self {
        Self::at(error.span, ErrorKind::Lexical, None)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self.kind {
            ErrorKind::UnexpectedToken => "unexpected token",
            ErrorKind::UnexpectedEof => "unexpected end of input",
            ErrorKind::Lexical => "lexical error",
            ErrorKind::Other => "parse error",
        };
        if self.span.start == self.span.end {
            write!(f, "{message} at byte {}", self.span.start)?;
        } else {
            write!(
                f,
                "{message} at bytes {}..{}",
                self.span.start, self.span.end
            )?;
        }
        if let Some((first, rest)) = self.expected.split_first() {
            write!(f, " (expected {first}")?;
            for expected in rest {
                write!(f, " or {expected}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}
