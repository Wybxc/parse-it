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

/// A repair applied before continuing from a syntax error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repair {
    /// A missing terminal was accepted without consuming real input.
    Insert {
        /// An empty source span at the insertion point.
        at: Span,
        /// The terminal that was inserted.
        expected: Expected,
    },
    /// A region was discarded to reach a synchronization token or EOF.
    Synchronize {
        /// The discarded byte range.
        skipped: Span,
    },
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
    /// A grammar repetition succeeded without advancing.
    NoProgress,
    /// A configured parser resource limit was exhausted.
    ResourceLimit,
    /// A matched value failed a fallible semantic action.
    Semantic,
    /// An explicit semantic predicate rejected an otherwise matching branch.
    Predicate,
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
    repair: Option<Box<Repair>>,
    lexical: Option<Box<LexError>>,
    detail: Option<Box<str>>,
    recovery_available: bool,
}

impl Error {
    /// Create a custom parser error at the given span.
    pub fn new(span: Span) -> Self {
        Self::at(span, ErrorKind::Other, None)
    }

    /// Create a semantic diagnostic with an explanatory message.
    pub fn semantic(span: Span, message: impl Into<Box<str>>) -> Self {
        let mut error = Self::at(span, ErrorKind::Semantic, None);
        error.detail = Some(message.into());
        error
    }

    /// Get the kind of failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The underlying lexical failure, if one occurred.
    pub fn lexical(&self) -> Option<&LexError> {
        self.lexical.as_deref()
    }

    pub(crate) fn is_hard(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::Lexical
                | ErrorKind::NoProgress
                | ErrorKind::ResourceLimit
                | ErrorKind::Semantic
        )
    }

    pub(crate) fn can_synchronize(&self) -> bool {
        !self.is_hard()
            || self.kind == ErrorKind::Semantic
            || self.lexical().is_some_and(LexError::is_recoverable)
    }

    pub(super) fn no_progress(span: Span) -> Self {
        Self::at(span, ErrorKind::NoProgress, None)
    }

    pub(super) fn resource(span: Span, detail: &'static str) -> Self {
        let mut error = Self::at(span, ErrorKind::ResourceLimit, None);
        error.detail = Some(detail.into());
        error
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

    /// The repair applied to this diagnostic, if any.
    pub fn repair(&self) -> Option<&Repair> {
        self.repair.as_deref()
    }

    /// Get the source range discarded by synchronization, if any.
    pub fn skipped(&self) -> Option<Span> {
        match self.repair() {
            Some(Repair::Synchronize { skipped }) => Some(*skipped),
            _ => None,
        }
    }

    pub(super) fn has_recovery_point(&self) -> bool {
        self.recovery_available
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
            repair: None,
            lexical: None,
            detail: None,
            recovery_available: false,
        }
    }

    pub(super) fn with_repair(mut self, repair: Repair) -> Self {
        self.repair = Some(Box::new(repair));
        self
    }

    pub(crate) fn merge(mut self, mut other: Self) -> Self {
        let recovery_available = self.recovery_available || other.recovery_available;
        self.recovery_available = recovery_available;
        other.recovery_available = recovery_available;
        let rank = |error: &Self| {
            let kind = match error.kind {
                ErrorKind::Other => 0,
                ErrorKind::Predicate => 2,
                ErrorKind::UnexpectedEof => 1,
                ErrorKind::UnexpectedToken => 2,
                ErrorKind::Lexical
                | ErrorKind::NoProgress
                | ErrorKind::ResourceLimit
                | ErrorKind::Semantic => 3,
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
        let mut diagnostic = Self::at(error.span, ErrorKind::Lexical, None);
        diagnostic.lexical = Some(Box::new(error));
        diagnostic
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self.kind {
            ErrorKind::UnexpectedToken => "unexpected token",
            ErrorKind::UnexpectedEof => "unexpected end of input",
            ErrorKind::Lexical => "lexical error",
            ErrorKind::NoProgress => "repetition did not consume a token",
            ErrorKind::ResourceLimit => "parser resource limit",
            ErrorKind::Other => "parse error",
            ErrorKind::Semantic => "semantic error",
            ErrorKind::Predicate => "semantic predicate did not match",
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
        if let Some(detail) = self
            .detail
            .as_deref()
            .or_else(|| self.lexical().and_then(|error| error.message.as_deref()))
        {
            write!(f, " ({detail})")?;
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

/// Parser control flow, kept separate from the diagnostic shown to a caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A matching attempt can backtrack.
    Mismatch(Error),
    /// A cut selected one alternative, which subsequently failed.
    Committed {
        /// The generated choice that owns the cut.
        boundary: u32,
        /// The failure at this boundary.
        error: Error,
    },
    /// A lexical, semantic, or resource failure that cannot backtrack normally.
    Fatal(Error),
}

impl Failure {
    #[doc(hidden)]
    pub fn predicate(span: Span) -> Self {
        Self::Mismatch(Error::at(span, ErrorKind::Predicate, None))
    }

    #[doc(hidden)]
    pub fn semantic(span: Span, error: impl IntoDiagnostic) -> Self {
        Self::Fatal(error.into_diagnostic(span))
    }

    /// View the diagnostic without consuming the failure.
    pub fn error(&self) -> &Error {
        match self {
            Self::Mismatch(error) | Self::Committed { error, .. } | Self::Fatal(error) => error,
        }
    }

    /// Convert a control-flow failure into its user-facing error.
    pub fn into_error(self) -> Error {
        match self {
            Self::Mismatch(error) | Self::Committed { error, .. } | Self::Fatal(error) => error,
        }
    }

    pub(crate) fn can_synchronize(&self) -> bool {
        self.error().can_synchronize()
    }

    pub(crate) fn with_recovery_point(mut self) -> Self {
        match &mut self {
            Self::Mismatch(error) | Self::Committed { error, .. } | Self::Fatal(error) => {
                error.recovery_available = true;
            }
        }
        self
    }

    pub(super) fn without_commit(self) -> Self {
        match self {
            Self::Committed { error, .. } => Self::Mismatch(error),
            other => other,
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        if error.is_hard() {
            Self::Fatal(error)
        } else {
            Self::Mismatch(error)
        }
    }
}

impl From<LexError> for Failure {
    fn from(error: LexError) -> Self {
        Self::Fatal(error.into())
    }
}

/// Convert a fallible Rust semantic action error into a parse diagnostic.
pub trait IntoDiagnostic {
    /// Report the error over the source matched by the production.
    fn into_diagnostic(self, span: Span) -> Error;
}

impl IntoDiagnostic for Error {
    fn into_diagnostic(self, _: Span) -> Error {
        self
    }
}

macro_rules! semantic_diagnostics {
    ($($ty:ty),* $(,)?) => {
        $(impl IntoDiagnostic for $ty {
            fn into_diagnostic(self, span: Span) -> Error {
                Error::semantic(span, self.to_string())
            }
        })*
    };
}

semantic_diagnostics!(
    &str,
    String,
    std::num::ParseIntError,
    std::num::ParseFloatError,
    std::num::TryFromIntError,
    std::str::Utf8Error,
    std::io::Error,
    std::fmt::Error,
);
