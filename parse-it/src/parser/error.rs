use std::{fmt, num::NonZeroUsize};

use crate::lexer::{LexError, Span};

use super::TokenIndex;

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
    /// The description supplied by a labeled grammar rule.
    Label(&'static str),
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
            Self::Label(label) => f.write_str(label),
            Self::EndOfInput => f.write_str("end of input"),
            Self::NegativeLookahead => f.write_str("negative lookahead to succeed"),
        }
    }
}

/// A repair applied before continuing from a syntax error.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Repair {
    /// A missing terminal was accepted without consuming real input.
    Insert {
        /// An empty source span at the insertion point.
        at: Span,
        /// The terminal that was inserted.
        expected: Expected,
    },
    /// One unexpected token was removed.
    Delete {
        /// The discarded token's source span.
        span: Span,
    },
    /// One unexpected token was replaced with the expected token.
    Replace {
        /// The source span of the replaced token.
        span: Span,
        /// The token that was substituted.
        expected: Expected,
    },
    /// A user-defined recovery parser accepted a replacement value.
    Custom {
        /// The source range consumed by that recovery.
        consumed: Span,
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

/// Diagnostic severity for user interfaces and editor integrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Parsing failed or required a repair.
    Error,
    /// A nonfatal issue reported by an integration.
    Warning,
    /// Additional information.
    Note,
}

/// An annotation on a source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// The annotation's source range in bytes.
    pub span: Span,
    /// The accompanying explanation.
    pub message: String,
}

/// An editor- and renderer-independent parse diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// How the diagnostic should be presented.
    pub severity: Severity,
    /// The parser's classification, if available.
    pub code: Option<ErrorKind>,
    /// A human-readable description.
    pub message: String,
    /// The main source range.
    pub primary: Span,
    /// Additional source annotations.
    pub labels: Vec<Label>,
    /// The expectations at the mismatch in grammar order.
    pub expected: Vec<Expected>,
    /// The repair selected by the recovering parse, if any.
    pub repair: Option<Repair>,
}

/// A location expressed using one-based lines and Unicode scalar columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLocation {
    /// The line number, beginning at 1.
    pub line: usize,
    /// The column number, beginning at 1.
    pub column: usize,
}

impl SourceLocation {
    /// Locate a UTF-8 byte offset. Invalid offsets have no source location.
    pub fn at(source: &str, offset: usize) -> Option<Self> {
        let prefix = source.get(..offset)?;
        let line_prefix = prefix.rsplit_once('\n').map_or(prefix, |(_, tail)| tail);
        Some(Self {
            line: prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
            column: line_prefix.chars().count() + 1,
        })
    }
}

impl Diagnostic {
    /// Render the first line of the primary range and any secondary labels.
    pub fn render(&self, source: &str) -> String {
        use std::fmt::Write as _;

        let mut rendered = self.message.clone();
        if let Some(location) = SourceLocation::at(source, self.primary.start) {
            let before = &source[..self.primary.start];
            let line_start = before.rfind('\n').map_or(0, |index| index + 1);
            let tail = &source[line_start..];
            let line = tail.split('\n').next().unwrap_or_default();
            let line = line.strip_suffix('\r').unwrap_or(line);
            let line_end = line_start + line.len();
            let start = self.primary.start.min(line_end);
            let end = self.primary.end.clamp(start, line_end);
            let padding: String = source[line_start..start]
                .chars()
                .map(|ch| if ch == '\t' { '\t' } else { ' ' })
                .collect();
            let width = source
                .get(start..end)
                .map_or(0, |text| text.chars().count());
            let marker = "^".repeat(width.max(1));
            let _ = write!(
                rendered,
                "\n --> {}:{}\n  |\n{} | {}\n  | {}{}",
                location.line, location.column, location.line, line, padding, marker,
            );
        }
        for label in &self.labels {
            if let Some(location) = SourceLocation::at(source, label.span.start) {
                let _ = write!(
                    rendered,
                    "\n = {}:{} {}",
                    location.line, location.column, label.message
                );
            } else {
                let _ = write!(rendered, "\n = {}", label.message);
            }
        }
        rendered
    }
}

/// An error that occurred during parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The UTF-8 byte range in the source where parsing failed.
    pub span: Span,
    kind: ErrorKind,
    expected: Vec<Expected>,
    details: Option<Box<ErrorDetails>>,
    token_index: Option<NonZeroUsize>,
    recovery_available: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ErrorDetails {
    repair: Option<Repair>,
    lexical: Option<LexError>,
    message: Option<Box<str>>,
    labels: Vec<Label>,
}

impl Error {
    /// Create a custom parser error at the given span.
    pub fn new(span: Span) -> Self {
        Self::at(span, ErrorKind::Other, None)
    }

    /// Create a semantic diagnostic with an explanatory message.
    pub fn semantic(span: Span, message: impl Into<Box<str>>) -> Self {
        let mut error = Self::at(span, ErrorKind::Semantic, None);
        error.details_mut().message = Some(message.into());
        error
    }

    /// Attach additional source information to this error.
    pub fn with_label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.details_mut().labels.push(Label {
            span,
            message: message.into(),
        });
        self
    }

    /// Get an owned diagnostic for presentation.
    pub fn diagnostic(&self) -> Diagnostic {
        let mut message = self.description().to_owned();
        let _ = self.write_notes(&mut message);
        Diagnostic {
            severity: Severity::Error,
            code: Some(self.kind),
            message,
            primary: self.span,
            labels: self
                .details
                .as_ref()
                .map_or_else(Vec::new, |details| details.labels.clone()),
            expected: self.expected.clone(),
            repair: self.repair().cloned(),
        }
    }

    pub(super) fn at_token(mut self, token: TokenIndex) -> Self {
        self.token_index = NonZeroUsize::new(token.get().saturating_add(1));
        self
    }

    pub(super) fn relocate_plain(
        &mut self,
        relocate_span: impl FnOnce(Span) -> Option<Span>,
        relocate_index: impl FnOnce(usize) -> Option<usize>,
    ) -> Option<()> {
        if self.details.is_some() {
            return None;
        }
        self.span = relocate_span(self.span)?;
        if let Some(index) = self.token_index {
            let index = relocate_index(index.get() - 1)?;
            self.token_index = NonZeroUsize::new(index.checked_add(1)?);
        }
        Some(())
    }

    pub(super) fn label_at(&mut self, token: TokenIndex, label: &'static str) {
        if self.token_index.map(NonZeroUsize::get) == Some(token.get().saturating_add(1))
            && matches!(
                self.kind,
                ErrorKind::UnexpectedToken | ErrorKind::UnexpectedEof
            )
        {
            self.expected.clear();
            self.expected.push(Expected::Label(label));
        }
    }

    /// Get the kind of failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The underlying lexical failure, if one occurred.
    pub fn lexical(&self) -> Option<&LexError> {
        self.details
            .as_ref()
            .and_then(|details| details.lexical.as_ref())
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
        error.details_mut().message = Some(detail.into());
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
        self.details
            .as_ref()
            .and_then(|details| details.repair.as_ref())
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
            details: None,
            token_index: None,
            recovery_available: false,
        }
    }

    fn details_mut(&mut self) -> &mut ErrorDetails {
        self.details.get_or_insert_with(Box::default)
    }

    pub(super) fn with_repair(mut self, repair: Repair) -> Self {
        self.details_mut().repair = Some(repair);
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
            (error.span.start, error.token_index, kind, error.span.end)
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
        if let Some(details) = other.details {
            for label in details.labels {
                let labels = &mut self.details_mut().labels;
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
        }
        self
    }
}

impl From<LexError> for Error {
    fn from(error: LexError) -> Self {
        let mut diagnostic = Self::at(error.span, ErrorKind::Lexical, None);
        diagnostic.details_mut().lexical = Some(error);
        diagnostic
    }
}

impl Error {
    fn description(&self) -> &'static str {
        match self.kind {
            ErrorKind::UnexpectedToken => "unexpected token",
            ErrorKind::UnexpectedEof => "unexpected end of input",
            ErrorKind::Lexical => "lexical error",
            ErrorKind::NoProgress => "repetition did not consume a token",
            ErrorKind::ResourceLimit => "parser resource limit",
            ErrorKind::Other => "parse error",
            ErrorKind::Semantic => "semantic error",
            ErrorKind::Predicate => "semantic predicate did not match",
        }
    }

    fn write_notes(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(detail) = self
            .details
            .as_ref()
            .and_then(|details| details.message.as_deref())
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

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = self.description();
        if self.span.start == self.span.end {
            write!(f, "{message} at byte {}", self.span.start)?;
        } else {
            write!(
                f,
                "{message} at bytes {}..{}",
                self.span.start, self.span.end
            )?;
        }
        self.write_notes(f)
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
    pub(super) fn predicate_at(span: Span, token: TokenIndex) -> Self {
        Self::Mismatch(Error::at(span, ErrorKind::Predicate, None).at_token(token))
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
