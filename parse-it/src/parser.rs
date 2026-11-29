//! Parser checkpoints, diagnostics and transactional input.

mod buffer;
mod error;
pub(crate) mod incremental;
mod syntax;

use std::{cell::RefCell, ops::Range, rc::Rc};

use self::buffer::{Entry, TokenBuffer};
pub use self::incremental::{SyntaxReuse, SyntaxSession};

pub use crate::entry::{Configured, ParseEntry};

pub use self::error::{
    Diagnostic, Error, ErrorKind, Expected, Failure, IntoDiagnostic, Label, Repair, Severity,
    SourceLocation,
};

use self::syntax::Event;
pub use self::syntax::{
    DependencyRange, GreenNode, SyntaxEditError, SyntaxElement, SyntaxToken, SyntaxTokenId,
    SyntaxTokenKind, SyntaxTree,
};

use crate::{
    effects::Environment,
    lexer::{Span, TryConvert},
    LexIt, LexerState,
};

#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RepairStrategy {
    Insert,
    Delete,
    Replace,
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum LiteralHead {
    Character(char),
    Literal(&'static str),
}

impl LiteralHead {
    fn expected(self) -> Expected {
        match self {
            Self::Character(value) => Expected::Char(value),
            Self::Literal(value) => Expected::Literal(value.into()),
        }
    }
}

pub(crate) enum ParsePass {
    Strict,
    Recovering,
}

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
    /// The parsed value, including placeholders, if parsing reached the end.
    pub output: Option<T>,
    /// Committed repairs and any error that prevented a complete parse.
    pub errors: Vec<Error>,
}

/// A parsed value and its byte range in the original source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Spanned<T> {
    /// The parsed semantic value.
    pub value: T,
    /// The range from the first matched token to the last.
    pub span: Span,
}

#[doc(hidden)]
pub fn copy_named_capture<T: Copy>(capture: &T) -> T {
    *capture
}

/// An event index in the token stream, independent of source byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TokenIndex(usize);

impl TokenIndex {
    /// The number of input events preceding this position.
    pub fn get(self) -> usize {
        self.0
    }
}

/// A parser position tied to a single input session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Checkpoint {
    session: usize,
    index: TokenIndex,
    offset: usize,
}

impl Checkpoint {
    /// The index of the next input event.
    pub fn token_index(self) -> TokenIndex {
        self.index
    }

    /// The byte offset after the previously consumed input.
    pub fn offset(self) -> usize {
        self.offset
    }
}

/// Bounds on recursive parsing and work that does not advance the input.
#[derive(Debug, Clone, Copy)]
pub struct ResourceLimits {
    /// Maximum number of active rule invocations.
    pub max_rule_depth: usize,
    /// Maximum number of consecutive virtual tokens at one source offset.
    pub max_virtual_tokens: usize,
    /// Maximum consecutive empty successes of a bounded repetition.
    pub max_empty_iterations: usize,
    /// Maximum number of zero-width repairs committed in one parse.
    pub max_insertions: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_rule_depth: 128,
            max_virtual_tokens: 1024,
            max_empty_iterations: 1024,
            max_insertions: 64,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ParseEffects {
    pub(crate) farthest: Option<Error>,
    pub(crate) recovered: Vec<Error>,
    retry_repetition: bool,
    insertion: Option<Rc<Insertion>>,
    events: Vec<Event>,
    inspected: usize,
}

impl ParseEffects {
    pub(crate) fn note(&mut self, error: Error) {
        self.farthest = Some(match self.farthest.take() {
            Some(previous) => previous.merge(error),
            None => error,
        });
    }
}

#[derive(Debug)]
struct Insertion {
    id: usize,
    key: (TokenIndex, u32),
    count: usize,
    previous: Option<Rc<Self>>,
}

/// A parser position and its speculative effects over a shared input session.
///
/// A fork reads the same buffered tokens. Its position and diagnostic effects
/// are committed only when the caller explicitly accepts the fork.
///
/// ```
/// use parse_it::{CharLexer, ParserState};
///
/// let mut state = ParserState::<CharLexer>::new("aé");
/// let mut fork = state.fork();
/// assert_eq!(fork.parse_char('a').unwrap(), 'a');
/// assert!(fork.parse_char('b').is_err());
/// assert_eq!(fork.offset(), 1);
/// state.advance_to(&fork);
/// assert_eq!(state.parse_char('é').unwrap(), 'é');
/// assert!(state.is_empty());
/// ```
pub struct ParserState<'src, L: LexIt, E: Environment = ()> {
    input: Rc<RefCell<TokenBuffer<'src, L>>>,
    position: Checkpoint,
    effects: ParseEffects,
    recovering: bool,
    recovery_seed: Option<(TokenIndex, usize)>,
    tracing: bool,
    depth: usize,
    limits: ResourceLimits,
    choice: Option<u32>,
    cut: bool,
    insertions: Option<Rc<Insertion>>,
    environment: E,
    transaction: RefCell<Option<E::Mark>>,
}

impl<'src, L: LexIt> ParserState<'src, L> {
    /// Create a new parser session for this source.
    pub fn new(input: &'src str) -> Self {
        Self::with_limits(input, ResourceLimits::default())
    }

    /// Create a session with custom resource limits.
    pub fn with_limits(input: &'src str, limits: ResourceLimits) -> Self {
        Self::with_environment(input, limits, ())
    }
}

impl<'src, L: LexIt> ParserState<'src, L> {
    fn with_syntax_cache(
        source: &'src str,
        limits: ResourceLimits,
        cache: incremental::SharedCache,
    ) -> Self {
        let mut input = LexerState::new(source);
        input.set_syntax_cache(cache);
        Self::from_lexer_input(input, limits, ())
    }
}

impl<'src, L: LexIt, E: Environment> ParserState<'src, L, E> {
    #[doc(hidden)]
    pub fn with_environment(input: &'src str, limits: ResourceLimits, environment: E) -> Self {
        Self::from_lexer_input(LexerState::new(input), limits, environment)
    }

    fn from_lexer_input(input: LexerState<'src>, limits: ResourceLimits, environment: E) -> Self {
        let position = Checkpoint {
            session: input.id(),
            index: TokenIndex(0),
            offset: 0,
        };
        Self {
            input: Rc::new(RefCell::new(TokenBuffer::new(
                input,
                limits.max_virtual_tokens,
            ))),
            position,
            effects: ParseEffects::default(),
            recovering: false,
            recovery_seed: None,
            tracing: false,
            depth: 0,
            limits,
            choice: None,
            cut: false,
            insertions: None,
            environment,
            transaction: RefCell::new(None),
        }
    }

    #[doc(hidden)]
    pub fn environment(&self) -> &E {
        &self.environment
    }

    /// Get the current parsing checkpoint.
    pub fn cursor(&self) -> Checkpoint {
        self.position
    }

    /// The byte offset after the previously consumed input.
    pub fn offset(&self) -> usize {
        self.position.offset
    }

    /// The original source text.
    pub fn source(&self) -> &'src str {
        self.input.borrow().source()
    }

    /// The source range between a previous checkpoint and this position.
    ///
    /// For a recognized token range, leading and trailing trivia are excluded.
    ///
    /// # Panics
    /// Panics if the checkpoint comes from another session or is ahead of this position.
    pub fn span_since(&self, start: Checkpoint) -> Span {
        assert_eq!(
            self.position.session, start.session,
            "checkpoint belongs to another input"
        );
        assert!(
            start.index <= self.position.index,
            "checkpoint is ahead of the parser"
        );
        self.input
            .borrow()
            .span(start.index.0, self.position.index.0)
            .unwrap_or_else(|| Span::empty(start.offset))
    }

    /// Match a borrowed token, committing only when the conversion succeeds.
    ///
    /// The closure may return owned values or references into the source.
    pub fn parse_with<T>(
        &mut self,
        matches: impl FnOnce(&L::Token<'src>) -> Option<T>,
    ) -> Result<T, Error> {
        self.parse_token(|| None, |token, _| matches(token))
    }

    #[doc(hidden)]
    pub fn parse_pattern<T>(
        &mut self,
        pattern: &'static str,
        matches: impl FnOnce(&L::Token<'src>) -> Option<T>,
    ) -> Result<T, Error> {
        self.parse_token(
            || Some(Expected::Pattern(pattern)),
            |token, _| matches(token),
        )
    }

    /// Parse a token convertible to the target type.
    pub fn parse_type<T>(&mut self) -> Result<T, Error>
    where
        L::Token<'src>: TryConvert<T>,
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
    pub fn parse_str(&mut self, literal: &str) -> Result<&'src str, Error> {
        self.parse_token(
            || Some(Expected::Literal(literal.to_owned())),
            |_, lexeme| (lexeme == literal).then_some(lexeme),
        )
    }

    fn parse_token<T>(
        &mut self,
        expected: impl FnOnce() -> Option<Expected>,
        matches: impl FnOnce(&L::Token<'src>, &'src str) -> Option<T>,
    ) -> Result<T, Error> {
        let (matched, span) = {
            let mut input = self.input.borrow_mut();
            let source = input.source();
            match input.at(self.position.index.0) {
                Entry::Token { value, span } => {
                    let matched =
                        matches(value, &source[span.start..span.end]).ok_or_else(|| {
                            Error::unexpected(*span, expected()).at_token(self.position.index)
                        })?;
                    (matched, *span)
                }
                Entry::End(offset) => {
                    return Err(Error::eof(*offset, expected()).at_token(self.position.index))
                }
                Entry::Error { error, .. } => return Err(error.as_ref().clone().into()),
            }
        };
        self.record_token(SyntaxTokenKind::Matched, span, Some(self.position.index));
        self.position.index.0 += 1;
        self.position.offset = span.end;
        Ok(matched)
    }

    /// Report a custom error at the current byte offset.
    pub fn error(&self) -> Error {
        Error::new(Span::empty(self.offset())).at_token(self.position.index)
    }

    #[doc(hidden)]
    pub fn describe_rule(
        &self,
        start: Checkpoint,
        label: &'static str,
        mut failure: Failure,
    ) -> Failure {
        if let Failure::Mismatch(error) = &mut failure {
            error.label_at(start.token_index(), label);
        }
        failure
    }

    #[doc(hidden)]
    pub fn reject_predicate(&self, start: Checkpoint) -> Failure {
        Failure::predicate_at(self.span_since(start), start.token_index())
    }

    /// Whether the lexer reached the end of the token stream.
    pub fn is_empty(&self) -> bool {
        matches!(
            self.input.borrow_mut().at(self.position.index.0),
            Entry::End(_)
        )
    }

    /// Advance to an accepted fork and commit its diagnostic effects.
    ///
    /// # Panics
    /// Panics if the fork belongs to another session or is behind this position.
    pub fn advance_to(&mut self, other: &Self) {
        if self.tracing
            && (self.position.index < other.position.index
                || self.repair_snapshot() != other.repair_snapshot())
        {
            self.effects.events.extend_from_slice(&other.effects.events);
        }
        self.advance_to_cursor(other.cursor());
        other.commit_transaction();
        if self.choice == other.choice {
            self.cut |= other.cut;
        }
        self.effects.retry_repetition |= other.effects.retry_repetition;
        if let Some(error) = &other.effects.farthest {
            self.effects.note(error.clone());
        }
        if let Some(insertion) = &other.effects.insertion {
            self.insertions = Some(insertion.clone());
            self.effects.insertion = Some(insertion.clone());
        }
        for error in &other.effects.recovered {
            if !self.effects.recovered.contains(error) {
                self.effects.recovered.push(error.clone());
            }
        }
    }

    /// Advance to a checkpoint from this session.
    ///
    /// # Panics
    /// Panics if the checkpoint belongs to another session or is behind this position.
    pub fn advance_to_cursor(&mut self, cursor: Checkpoint) {
        assert_eq!(
            cursor.session, self.position.session,
            "checkpoint belongs to another input"
        );
        assert!(cursor.index >= self.position.index, "you cannot rewind");
        self.position = cursor;
    }

    /// Create a speculative parser position.
    pub fn fork(&self) -> Self {
        Self {
            input: self.input.clone(),
            position: self.position,
            effects: ParseEffects::default(),
            recovering: self.recovering,
            recovery_seed: self.recovery_seed,
            tracing: self.tracing,
            depth: self.depth,
            limits: self.limits,
            choice: self.choice,
            cut: false,
            insertions: self.insertions.clone(),
            environment: self.environment.clone(),
            transaction: RefCell::new(E::TRANSACTIONAL.then(|| self.environment.checkpoint())),
        }
    }

    fn commit_transaction(&self) {
        if let Some(mark) = self.transaction.borrow_mut().take() {
            self.environment.commit(mark);
        }
    }

    fn commit_from(&mut self, mut fork: Self) {
        fork.commit_transaction();
        self.apply(fork.cursor(), fork.take_effects());
    }

    #[doc(hidden)]
    pub fn parse_to_end<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Error> {
        self.evaluate_entry(true, parser)
    }

    pub(crate) fn parse_next<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Error> {
        self.evaluate_entry(false, parser)
    }

    pub(crate) fn prefix_with<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<Prefix<T>, Error> {
        let start = self.offset();
        let output = self.parse_next(parser)?;
        Ok(Prefix {
            output,
            consumed: Span {
                start,
                end: self.offset(),
            },
        })
    }

    fn evaluate_entry<T>(
        &mut self,
        complete: bool,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Error> {
        let mut fork = self.fork();
        let value = parser(&mut fork).map_err(Failure::into_error)?;
        if complete {
            fork.require_end()?;
        }
        self.commit_from(fork);
        Ok(value)
    }

    #[doc(hidden)]
    pub fn check_to_end(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Error> {
        let mut fork = self.fork();
        parser(&mut fork).map_err(Failure::into_error)?;
        fork.require_end()
    }

    #[doc(hidden)]
    pub fn syntax_to_end<T>(
        &self,
        mut parser: impl FnMut(&mut Self) -> Result<T, Failure>,
    ) -> SyntaxTree<'src> {
        self.syntax_with_passes(|fork, _| parser(fork))
    }

    pub(crate) fn syntax_with_passes<T>(
        &self,
        parser: impl FnMut(&mut Self, ParsePass) -> Result<T, Failure>,
    ) -> SyntaxTree<'src> {
        let mut trace = self.fork();
        trace.tracing = true;
        let start = trace.position.index;
        trace.input.borrow_mut().start_inspection(start.0);
        let report = trace.recover_with_passes(parser);
        trace.syntax_tree(start, report.errors, report.output.is_some())
    }

    #[doc(hidden)]
    pub fn syntax_to_end_once<T>(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> SyntaxTree<'src> {
        let mut trace = self.fork();
        trace.tracing = true;
        let start = trace.position.index;
        trace.input.borrow_mut().start_inspection(start.0);
        match trace.parse_to_end(parser) {
            Ok(_) => trace.syntax_tree(start, Vec::new(), true),
            Err(error) => trace.syntax_tree(start, vec![error], false),
        }
    }

    fn syntax_tree(
        &mut self,
        start: TokenIndex,
        errors: Vec<Error>,
        complete: bool,
    ) -> SyntaxTree<'src> {
        let inspected = self.input.borrow_mut().finish_inspection();
        let dependency = DependencyRange {
            consumed: start..self.position.index,
            inspected: start..TokenIndex(inspected),
        };
        SyntaxTree::build(
            self.source(),
            self.position.session,
            std::mem::take(&mut self.effects.events),
            errors.iter().map(Error::diagnostic).collect(),
            dependency,
            complete,
        )
    }

    /// Replay a compiler-certified syntax rule in an editor session.
    #[doc(hidden)]
    pub fn replay_syntax_rule(
        &mut self,
        id: usize,
        name: &'static str,
        parse: impl FnOnce(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        if !self.tracing || self.recovering || self.repair_snapshot() != 0 || E::TRANSACTIONAL {
            return self.syntax_rule(name, parse);
        }
        let cache = self.input.borrow().syntax_cache();
        let Some(cache) = cache else {
            return self.syntax_rule(name, parse);
        };
        let key = incremental::RuleKey {
            id,
            token: self.position.index.0,
            depth: self.depth,
        };
        let saved = cache.borrow_mut().rule_at(key, self.position.session);
        if let Some(mut value) = saved {
            let extent = value.end.index.0.max(value.effects.inspected);
            if let Some(last) = extent.checked_sub(1) {
                self.input.borrow_mut().fill_to(last);
            }
            if let Some(fragment) = value.fragment {
                value.effects.events.push(Event::Fragment(fragment));
            }
            self.apply(value.end, value.effects);
            return Ok(());
        }

        let mut fork = self.fork();
        let start = self.cursor();
        self.input.borrow_mut().start_inspection(key.token);
        fork.effects.events.push(Event::Start(name));
        let result = parse(&mut fork);
        let inspected = self.input.borrow_mut().finish_inspection();
        result?;
        let end = fork.cursor();
        let mut effects = fork.take_effects();
        effects.inspected = inspected;
        let fragment = if L::RELOCATABLE_CHAR_EVENTS {
            let anchor = |pos: Checkpoint| syntax::Anchor {
                byte: pos.offset,
                token: pos.index,
            };
            syntax::Fragment::freeze(
                name,
                anchor(start),
                anchor(end),
                TokenIndex(inspected),
                &effects.events[1..],
            )
        } else {
            None
        };
        if fragment.is_some() {
            effects.events.clear();
        } else {
            effects.events.push(Event::Finish(DependencyRange {
                consumed: start.index..end.index,
                inspected: start.index..TokenIndex(inspected),
            }));
        }
        cache.borrow_mut().record_rule(
            key,
            incremental::RuleValue {
                start_offset: start.offset,
                end,
                effects: effects.clone(),
                fragment: fragment.clone(),
            },
        );
        if let Some(fragment) = fragment {
            effects.events.push(Event::Fragment(fragment));
        }
        self.apply(end, effects);
        Ok(())
    }

    #[doc(hidden)]
    pub fn syntax_rule<T>(
        &mut self,
        name: &'static str,
        parse: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if !self.tracing {
            return parse(self);
        }
        let event_start = self.effects.events.len();
        let token_start = self.position.index;
        self.input.borrow_mut().start_inspection(token_start.0);
        self.effects.events.push(Event::Start(name));
        let result = parse(self);
        let end = TokenIndex(self.input.borrow_mut().finish_inspection());
        if result.is_ok() {
            self.effects.events.push(Event::Finish(DependencyRange {
                consumed: token_start..self.position.index,
                inspected: token_start..end,
            }));
        } else {
            self.effects.events.truncate(event_start);
        }
        result
    }

    fn record_token(&mut self, kind: SyntaxTokenKind, span: Span, index: Option<TokenIndex>) {
        if self.tracing {
            self.effects
                .events
                .push(Event::Token(SyntaxToken { kind, span, index }));
        }
    }

    fn record_repair(&mut self, error: Error) {
        if self.tracing {
            match error.repair() {
                Some(Repair::Insert { at, expected }) => {
                    self.record_token(SyntaxTokenKind::Inserted(expected.clone()), *at, None);
                }
                Some(Repair::Replace { span, expected }) => {
                    self.record_token(
                        SyntaxTokenKind::Inserted(expected.clone()),
                        Span::empty(span.end),
                        None,
                    );
                }
                _ => {}
            }
            self.effects
                .events
                .push(Event::Error(Box::new(error.diagnostic())));
        }
        self.effects.recovered.push(error);
    }

    #[doc(hidden)]
    pub fn recover_to_end<T>(
        &mut self,
        mut parser: impl FnMut(&mut Self) -> Result<T, Failure>,
    ) -> ParseReport<T> {
        self.recover_with_passes(|fork, _| parser(fork))
    }

    fn recover_with_passes<T>(
        &mut self,
        mut parser: impl FnMut(&mut Self, ParsePass) -> Result<T, Failure>,
    ) -> ParseReport<T> {
        match self.parse_to_end(|fork| {
            fork.recovering = false;
            parser(fork, ParsePass::Strict)
        }) {
            Ok(value) => {
                return ParseReport {
                    output: Some(value),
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
        let mut fork = self.fork();
        fork.enable_recovery();
        let result = parser(&mut fork, ParsePass::Recovering)
            .map_err(Failure::into_error)
            .and_then(|output| fork.require_end().map(|()| output));
        let mut errors = std::mem::take(&mut fork.effects.recovered);
        let output = match result {
            Ok(value) => {
                self.commit_from(fork);
                Some(value)
            }
            Err(error) => {
                if self.tracing {
                    self.position = fork.position;
                    self.effects.events = std::mem::take(&mut fork.effects.events);
                }
                errors.push(error);
                None
            }
        };
        ParseReport { output, errors }
    }

    pub(crate) fn enable_recovery(&mut self) {
        self.recovering = true;
    }

    pub(crate) fn is_recovering(&self) -> bool {
        self.recovering
    }

    pub(crate) fn enter_seed_growth(&mut self) {
        if self.recovering {
            self.recovery_seed = Some((self.position.index, self.repair_snapshot()));
        }
    }

    pub(crate) fn sees_recovering_seed(&self) -> bool {
        // A strict choice probe can extend the active seed while forbidding
        // new repairs. A different cursor or repair history starts a new rule.
        !self.recovering
            && self.recovery_seed == Some((self.position.index, self.repair_snapshot()))
    }

    pub(crate) fn is_tracing(&self) -> bool {
        self.tracing
    }

    pub(crate) fn memo_position(&self) -> (Checkpoint, usize) {
        (self.cursor(), self.depth)
    }

    pub(crate) fn repair_snapshot(&self) -> usize {
        self.insertions.as_ref().map_or(0, |insertion| insertion.id)
    }

    pub(crate) fn rule_fork(&self) -> Result<Self, Failure> {
        if self.depth >= self.limits.max_rule_depth {
            return Err(Failure::Fatal(Error::resource(
                Span::empty(self.offset()),
                "rule depth limit exceeded",
            )));
        }
        let mut fork = self.fork();
        fork.depth += 1;
        fork.choice = None;
        Ok(fork)
    }

    pub(crate) fn inspection_extent(&self) -> usize {
        if self.tracing {
            self.input.borrow().current_inspection().unwrap_or(0)
        } else {
            0
        }
    }

    pub(crate) fn replay_inspection(&self, extent: usize) {
        if self.tracing {
            self.input.borrow_mut().extend_inspection(extent);
        }
    }

    pub(crate) fn take_effects(&mut self) -> ParseEffects {
        self.effects.inspected = self.inspection_extent();
        std::mem::take(&mut self.effects)
    }

    pub(crate) fn apply(&mut self, end: Checkpoint, effects: ParseEffects) {
        self.advance_to_cursor(end);
        if let Some(error) = effects.farthest {
            self.effects.note(error);
        }
        self.effects.recovered.extend(effects.recovered);
        self.effects.events.extend(effects.events);
        self.replay_inspection(effects.inspected);
        self.effects.retry_repetition |= effects.retry_repetition;
        if let Some(insertion) = effects.insertion {
            self.insertions = Some(insertion.clone());
            self.effects.insertion = Some(insertion);
        }
    }

    #[doc(hidden)]
    pub fn require_end(&mut self) -> Result<(), Error> {
        self.end()
            .map_err(|failure| self.take_error(failure.into_error()))
    }

    pub(crate) fn take_error(&mut self, error: Error) -> Error {
        if error.is_hard() {
            return error;
        }
        match self.effects.farthest.take() {
            Some(farthest) => farthest.merge(error),
            None => error,
        }
    }

    pub(crate) fn resolve(&mut self, failure: Failure) -> Failure {
        match failure {
            Failure::Mismatch(error) => {
                let error = self.take_error(error);
                match self.choice {
                    Some(boundary) if self.cut => Failure::Committed { boundary, error },
                    _ => Failure::Mismatch(error),
                }
            }
            other => other,
        }
    }

    #[doc(hidden)]
    pub fn cut(&mut self) {
        self.cut = true;
    }

    #[doc(hidden)]
    pub fn end(&self) -> Result<(), Failure> {
        match self.input.borrow_mut().at(self.position.index.0) {
            Entry::End(_) => Ok(()),
            Entry::Token { span, .. } => Err(Error::unexpected(*span, Some(Expected::EndOfInput))
                .at_token(self.position.index)
                .into()),
            Entry::Error { error, .. } => Err(error.as_ref().clone().into()),
        }
    }

    #[doc(hidden)]
    pub fn rule<T>(
        &mut self,
        recovery_point: bool,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
        recover: impl FnOnce(&mut Self, Failure) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut fork = self.rule_fork()?;
        let value = match parser(&mut fork) {
            Ok(value) => value,
            Err(failure) => {
                let failure = fork.resolve(failure);
                if !self.recovering || !failure.can_synchronize() {
                    return Err(if recovery_point && failure.can_synchronize() {
                        failure.with_recovery_point()
                    } else {
                        failure
                    });
                }
                drop(fork);
                fork = self.rule_fork()?;
                recover(&mut fork, failure)?
            }
        };
        self.commit_from(fork);
        Ok(value)
    }

    #[doc(hidden)]
    pub fn external<T>(
        &mut self,
        consumes: bool,
        call: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        self.rule(
            false,
            |input| {
                let start = input.cursor();
                let output = call(input)?;
                if consumes && input.cursor().token_index() == start.token_index() {
                    return Err(Failure::Fatal(Error::resource(
                        Span::empty(input.offset()),
                        "external parser did not satisfy #[consumes_input]",
                    )));
                }
                Ok(output)
            },
            |_, failure| Err(failure),
        )
    }

    #[doc(hidden)]
    pub fn choose_one<T>(
        &mut self,
        boundary: u32,
        branch: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let (value, fork) = self.try_branch(boundary, self.recovering, branch)?;
        self.commit_from(fork);
        Ok(value)
    }

    #[doc(hidden)]
    pub fn choose<T>(
        &mut self,
        boundary: u32,
        alternatives: usize,
        strict_first: bool,
        mut branch: impl FnMut(&mut Self, usize) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut indices = 0..alternatives;
        if self.recovering && alternatives > 1 && strict_first {
            let mut strict = self.fork();
            match strict.choose_in(boundary, indices.clone(), false, &mut branch) {
                Ok((value, index)) => {
                    // An explicitly recoverable item may extend a greedy
                    // repetition that otherwise ended a successful branch.
                    // Retry only the branch already selected in strict mode.
                    if strict.effects.retry_repetition && E::TRANSACTIONAL {
                        let strict_end = strict.position.index;
                        drop(value);
                        drop(strict);
                        return self.try_extending_transaction(
                            boundary,
                            index,
                            strict_end,
                            &mut branch,
                        );
                    }
                    if strict.effects.retry_repetition {
                        let mut repaired = self.fork();
                        match repaired.choose_in(boundary, index..index + 1, true, &mut branch) {
                            Ok((value, _)) if repaired.position.index > strict.position.index => {
                                self.commit_from(repaired);
                                return Ok(value);
                            }
                            Err((failure, _)) if !failure.can_synchronize() => return Err(failure),
                            _ => {}
                        }
                    }
                    self.commit_from(strict);
                    return Ok(value);
                }
                Err((Failure::Mismatch(_), _)) => {}
                Err((failure, _)) if !failure.can_synchronize() => return Err(failure),
                Err((_, Some(index))) => indices = index..index + 1,
                Err((failure, None)) => return Err(failure),
            }
        }
        self.choose_in(boundary, indices, self.recovering, &mut branch)
            .map(|(value, _)| value)
            .map_err(|(failure, _)| failure)
    }

    #[doc(hidden)]
    pub fn choose_literal<T>(
        &mut self,
        boundary: u32,
        heads: &[LiteralHead],
        strict_first: bool,
        select: impl FnOnce(&str) -> Option<usize>,
        mut branch: impl FnMut(&mut Self, usize) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let selected = if self.recovering {
            None
        } else {
            let mut input = self.input.borrow_mut();
            let source = input.source();
            match input.at(self.position.index.0) {
                Entry::Token { span, .. } => {
                    select(&source[span.start..span.end]).map(|index| (index, *span))
                }
                _ => None,
            }
        };
        let Some((index, span)) = selected else {
            return self.choose(boundary, heads.len(), strict_first, branch);
        };
        let token_index = self.position.index;
        let mismatch = |head: LiteralHead| {
            Error::unexpected(span, Some(head.expected())).at_token(token_index)
        };
        let mut failed = ParseEffects::default();
        match self.try_branch(boundary, false, |fork| branch(fork, index)) {
            Ok((value, fork)) => {
                for &head in &heads[..index] {
                    failed.note(mismatch(head));
                }
                if let Some(error) = failed.farthest {
                    self.effects.note(error);
                }
                self.commit_from(fork);
                Ok(value)
            }
            Err(Failure::Mismatch(error)) => {
                for &head in &heads[..index] {
                    failed.note(mismatch(head));
                }
                failed.note(error);
                for &head in &heads[index + 1..] {
                    failed.note(mismatch(head));
                }
                Err(Failure::Mismatch(
                    failed.farthest.expect("selected branch failed"),
                ))
            }
            Err(failure) => Err(failure),
        }
    }

    fn try_extending_transaction<T>(
        &mut self,
        boundary: u32,
        index: usize,
        strict_end: TokenIndex,
        branch: &mut impl FnMut(&mut Self, usize) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut repaired = self.fork();
        match repaired.choose_in(boundary, index..index + 1, true, branch) {
            Ok((value, _)) if repaired.position.index > strict_end => {
                self.commit_from(repaired);
                return Ok(value);
            }
            Err((failure, _)) if !failure.can_synchronize() => return Err(failure),
            _ => {}
        }
        drop(repaired);
        self.choose_in(boundary, index..index + 1, false, branch)
            .map(|(value, _)| value)
            .map_err(|(failure, _)| failure)
    }

    fn choose_in<T>(
        &mut self,
        boundary: u32,
        indices: Range<usize>,
        recovering: bool,
        branch: &mut impl FnMut(&mut Self, usize) -> Result<T, Failure>,
    ) -> Result<(T, usize), (Failure, Option<usize>)> {
        let mut failed = ParseEffects::default();
        for index in indices {
            match self.try_branch(boundary, recovering, |fork| branch(fork, index)) {
                Ok((value, fork)) => {
                    if let Some(error) = failed.farthest {
                        self.effects.note(error);
                    }
                    self.commit_from(fork);
                    return Ok((value, index));
                }
                Err(Failure::Mismatch(error)) => failed.note(error),
                Err(failure) => return Err((failure, Some(index))),
            }
        }
        Err((
            Failure::Mismatch(failed.farthest.unwrap_or_else(|| self.error())),
            None,
        ))
    }

    fn try_branch<T>(
        &self,
        boundary: u32,
        recovering: bool,
        branch: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<(T, Self), Failure> {
        let mut fork = self.fork();
        fork.choice = Some(boundary);
        fork.recovering = recovering;
        let value = branch(&mut fork).map_err(|failure| fork.resolve(failure))?;
        Ok((value, fork))
    }

    #[doc(hidden)]
    pub fn finish_growth(&mut self, failure: Failure) -> Result<(), Failure> {
        match failure {
            Failure::Mismatch(error) => {
                self.effects.note(error);
                Ok(())
            }
            failure => Err(failure),
        }
    }

    #[doc(hidden)]
    pub fn optional<T>(
        &mut self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<Option<T>, Failure> {
        let mut fork = self.fork();
        fork.recovering = false;
        match parser(&mut fork).map_err(|failure| fork.resolve(failure)) {
            Ok(value) => {
                self.cut |= fork.cut;
                self.commit_from(fork);
                Ok(Some(value))
            }
            Err(Failure::Mismatch(error)) => {
                self.effects.note(error);
                Ok(None)
            }
            Err(failure) => Err(failure),
        }
    }

    #[doc(hidden)]
    pub fn repeat<T>(
        &mut self,
        minimum: usize,
        maximum: Option<usize>,
        parser: impl FnMut(&mut Self) -> Result<T, Failure>,
    ) -> Result<Vec<T>, Failure> {
        self.repeat_with(minimum, maximum, parser, Vec::new(), Vec::push)
    }

    #[doc(hidden)]
    pub fn repeat_unit(
        &mut self,
        minimum: usize,
        maximum: Option<usize>,
        parser: impl FnMut(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        self.repeat_with(minimum, maximum, parser, (), |(), ()| {})
    }

    fn repeat_with<T, A>(
        &mut self,
        minimum: usize,
        maximum: Option<usize>,
        mut parser: impl FnMut(&mut Self) -> Result<T, Failure>,
        mut output: A,
        mut push: impl FnMut(&mut A, T),
    ) -> Result<A, Failure> {
        if maximum.is_some_and(|max| minimum > max) {
            return Err(Failure::Fatal(Error::resource(
                Span::empty(self.offset()),
                "minimum repetition bound exceeds the maximum",
            )));
        }
        let mut count = 0;
        let mut empty_run = 0;
        while maximum.is_none_or(|max| count < max) {
            let mut fork = self.fork();
            match parser(&mut fork).map_err(|failure| fork.resolve(failure)) {
                Ok(value) => {
                    let progressed = fork.position.index > self.position.index
                        || fork.repair_snapshot() != self.repair_snapshot();
                    if progressed {
                        empty_run = 0;
                    } else if maximum.is_none() {
                        return Err(Failure::Fatal(Error::no_progress(Span::empty(
                            self.offset(),
                        ))));
                    } else {
                        empty_run += 1;
                        if empty_run > self.limits.max_empty_iterations {
                            return Err(Failure::Fatal(Error::resource(
                                Span::empty(self.offset()),
                                "bounded repetition exceeded the consecutive empty match limit",
                            )));
                        }
                    }
                    self.cut |= fork.cut;
                    self.commit_from(fork);
                    push(&mut output, value);
                    count += 1;
                }
                Err(Failure::Mismatch(error)) if count >= minimum => {
                    self.effects.retry_repetition |= error.has_recovery_point();
                    self.effects.note(error);
                    break;
                }
                Err(failure) => return Err(failure),
            }
        }
        Ok(output)
    }

    #[doc(hidden)]
    pub fn separated<T>(
        &mut self,
        required: bool,
        trailing: bool,
        item: impl FnMut(&mut Self) -> Result<T, Failure>,
        separator: impl FnMut(&mut Self) -> Result<(), Failure>,
    ) -> Result<Vec<T>, Failure> {
        self.list(required, trailing, item, separator, Vec::new(), Vec::push)
    }

    #[doc(hidden)]
    pub fn separated_unit(
        &mut self,
        required: bool,
        trailing: bool,
        item: impl FnMut(&mut Self) -> Result<(), Failure>,
        separator: impl FnMut(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        self.list(required, trailing, item, separator, (), |(), ()| {})
    }

    fn list<T, A>(
        &mut self,
        required: bool,
        trailing: bool,
        mut item: impl FnMut(&mut Self) -> Result<T, Failure>,
        mut separator: impl FnMut(&mut Self) -> Result<(), Failure>,
        mut output: A,
        mut push: impl FnMut(&mut A, T),
    ) -> Result<A, Failure> {
        let mut first = self.fork();
        match item(&mut first).map_err(|failure| first.resolve(failure)) {
            Ok(value) => {
                self.accept_iteration(first)?;
                push(&mut output, value);
            }
            Err(Failure::Mismatch(error)) if !required => {
                self.effects.retry_repetition |= error.has_recovery_point();
                self.effects.note(error);
                return Ok(output);
            }
            Err(failure) => return Err(failure),
        }

        loop {
            let mut separator_fork = self.fork();
            if let Err(failure) = separator(&mut separator_fork) {
                self.finish_growth(separator_fork.resolve(failure))?;
                break;
            }
            let mut item_fork = separator_fork.fork();
            match item(&mut item_fork).map_err(|failure| item_fork.resolve(failure)) {
                Ok(value) => {
                    separator_fork.cut |= item_fork.cut;
                    separator_fork.commit_from(item_fork);
                    self.accept_iteration(separator_fork)?;
                    push(&mut output, value);
                }
                Err(Failure::Mismatch(error)) if trailing => {
                    drop(item_fork);
                    self.cut |= separator_fork.cut;
                    self.commit_from(separator_fork);
                    self.effects.note(error);
                    break;
                }
                Err(failure) => {
                    if let Failure::Mismatch(error) = &failure {
                        self.effects.retry_repetition |= error.has_recovery_point();
                    }
                    self.finish_growth(separator_fork.resolve(failure))?;
                    break;
                }
            }
        }
        Ok(output)
    }

    fn accept_iteration(&mut self, fork: Self) -> Result<(), Failure> {
        if fork.position.index == self.position.index
            && fork.repair_snapshot() == self.repair_snapshot()
        {
            return Err(Failure::Fatal(Error::no_progress(Span::empty(
                self.offset(),
            ))));
        }
        self.cut |= fork.cut;
        self.commit_from(fork);
        Ok(())
    }

    #[doc(hidden)]
    pub fn look_ahead<T>(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<(), Failure> {
        let mut fork = self.fork();
        fork.recovering = false;
        fork.recovery_seed = None;
        parser(&mut fork)
            .map(|_| ())
            .map_err(|failure| fork.resolve(failure).without_commit())
    }

    #[doc(hidden)]
    pub fn look_ahead_not<T>(
        &self,
        parser: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<(), Failure> {
        match self.look_ahead(parser) {
            Err(Failure::Mismatch(_)) => Ok(()),
            Err(failure) => Err(failure),
            Ok(()) => {
                let expected = Some(Expected::NegativeLookahead);
                let mut input = self.input.borrow_mut();
                match input.at(self.position.index.0) {
                    Entry::Token { span, .. } => Err(Error::unexpected(*span, expected)
                        .at_token(self.position.index)
                        .into()),
                    Entry::End(offset) => Err(Error::eof(*offset, expected)
                        .at_token(self.position.index)
                        .into()),
                    Entry::Error { error, .. } => Err(error.as_ref().clone().into()),
                }
            }
        }
    }

    #[doc(hidden)]
    pub fn expect(
        &mut self,
        site: u32,
        strategy: RepairStrategy,
        expected: impl FnOnce() -> Expected,
        mut terminal: impl FnMut(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let failure = match terminal(self) {
            Ok(()) => return Ok(()),
            Err(failure) if self.recovering => failure,
            Err(failure) => return Err(failure),
        };
        if strategy != RepairStrategy::Insert {
            if !matches!(failure, Failure::Mismatch(_))
                && !failure
                    .error()
                    .lexical()
                    .is_some_and(|error| error.is_recoverable())
            {
                return Err(failure);
            }
            let mut fork = self.fork();
            let span = match fork.discard_current() {
                Ok(span) => span,
                Err(Failure::Mismatch(_)) => return Err(failure),
                Err(error) => return Err(error),
            };
            let repair = match strategy {
                RepairStrategy::Delete => {
                    match terminal(&mut fork) {
                        Ok(()) => {}
                        Err(Failure::Mismatch(_)) => return Err(failure),
                        Err(error) => return Err(error),
                    }
                    Repair::Delete { span }
                }
                RepairStrategy::Replace => Repair::Replace {
                    span,
                    expected: expected(),
                },
                RepairStrategy::Insert => unreachable!(),
            };
            fork.record_repair(failure.into_error().with_repair(repair));
            self.commit_from(fork);
            return Ok(());
        }
        let Failure::Mismatch(error) = failure else {
            return Err(failure);
        };
        let key = (self.position.index, site);
        let mut entry = self.insertions.as_deref();
        while let Some(insertion) = entry {
            if insertion.key == key {
                return Err(Failure::Mismatch(error));
            }
            entry = insertion.previous.as_deref();
        }

        let count = self
            .insertions
            .as_ref()
            .map_or(0, |insertion| insertion.count);
        if count >= self.limits.max_insertions {
            return Err(Failure::Fatal(Error::resource(
                Span::empty(error.span.start),
                "insertion budget exhausted",
            )));
        }
        let insertion = Rc::new(Insertion {
            id: self.input.borrow_mut().next_repair_id(),
            key,
            count: count + 1,
            previous: self.insertions.clone(),
        });
        self.effects.insertion = Some(insertion.clone());
        self.insertions = Some(insertion);
        let at = Span::empty(error.span.start);
        self.record_repair(error.with_repair(Repair::Insert {
            at,
            expected: expected(),
        }));
        Ok(())
    }

    /// Discard one token or one recoverable lexer error at the current position.
    pub fn discard_current(&mut self) -> Result<Span, Failure> {
        let (span, end) = {
            let mut input = self.input.borrow_mut();
            match input.at(self.position.index.0) {
                Entry::Token { span, .. } => (*span, span.end),
                Entry::Error {
                    error,
                    resume: Some(end),
                } => (error.span, *end),
                Entry::Error {
                    error,
                    resume: None,
                } => return Err(error.as_ref().clone().into()),
                Entry::End(offset) => {
                    return Err(Error::eof(*offset, None)
                        .at_token(self.position.index)
                        .into())
                }
            }
        };
        let skipped = Span {
            start: span.start.clamp(self.offset(), end),
            end,
        };
        self.record_token(SyntaxTokenKind::Skipped, skipped, Some(self.position.index));
        self.position.index.0 += 1;
        self.position.offset = end;
        Ok(span)
    }

    #[doc(hidden)]
    pub fn recover_with<T>(
        &mut self,
        failure: Failure,
        recover: impl FnOnce(&mut Self, &Error) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let start = self.cursor();
        let error = failure.into_error();
        let value = recover(self, &error)?;
        if start.token_index() == self.cursor().token_index() {
            return Err(Failure::Fatal(Error::no_progress(Span::empty(
                self.offset(),
            ))));
        }
        let consumed = Span {
            start: start.offset(),
            end: self.offset(),
        };
        self.record_repair(error.with_repair(Repair::Custom { consumed }));
        Ok(value)
    }

    #[doc(hidden)]
    pub fn recover_until(
        &mut self,
        failure: Failure,
        until: &[&str],
        before: &[&str],
        balanced: &[(&str, &str)],
    ) -> Result<(), Failure> {
        let mut end = self.position;
        let mut input = self.input.borrow_mut();
        let source = input.source();
        let error_offset = failure.error().span.start;
        let mut closers: Vec<&str> = Vec::new();
        loop {
            match input.at(end.index.0) {
                Entry::Token { span, .. } => {
                    let lexeme = &source[span.start..span.end];
                    let nested_close = closers.iter().rposition(|&close| close == lexeme);
                    if nested_close.is_none() && before.contains(&lexeme) {
                        break;
                    }
                    end.index.0 += 1;
                    end.offset = span.end;
                    if let Some(depth) = nested_close {
                        closers.truncate(depth);
                    } else if closers.is_empty()
                        && span.start >= error_offset
                        && until.contains(&lexeme)
                    {
                        break;
                    } else if let Some((_, close)) =
                        balanced.iter().find(|(open, _)| *open == lexeme)
                    {
                        closers.push(close);
                    }
                }
                Entry::Error {
                    resume: Some(resume),
                    ..
                } => {
                    end.index.0 += 1;
                    end.offset = *resume;
                }
                Entry::Error {
                    error,
                    resume: None,
                } => return Err(error.as_ref().clone().into()),
                Entry::End(_) => break,
            }
        }
        if end.index == self.position.index {
            return Err(failure);
        }
        let skipped = Span {
            start: self.offset(),
            end: end.offset,
        };
        drop(input);
        self.record_token(SyntaxTokenKind::Skipped, skipped, None);
        self.position = end;
        self.record_repair(
            failure
                .into_error()
                .with_repair(Repair::Synchronize { skipped }),
        );
        Ok(())
    }
}

impl<L: LexIt, E: Environment> Drop for ParserState<'_, L, E> {
    fn drop(&mut self) {
        if let Some(mark) = self.transaction.get_mut().take() {
            self.environment.rollback(mark);
        }
    }
}
