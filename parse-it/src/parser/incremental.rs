//! Cross-revision replay of anchored matches and strict, effect-free rules.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use rustc_hash::FxHashMap;

use crate::{lexer::Observation, LexIt, ParseIt, Span, SyntaxEditError, SyntaxTree};

use super::{Checkpoint, ParseEffects, ParserState};

/// Reused computations during the last successful syntax-session update.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyntaxReuse {
    /// Anchored lexer selections reused from an earlier source revision.
    pub lexer_matches: usize,
    /// Strict rule evaluations reused from an earlier source revision.
    pub parser_rules: usize,
}

/// An editor session that can reuse computations before a source edit.
///
/// Generated ordinary parsers record strict rule results when their
/// recognition effects allow replay. Restartable lexers may also preserve
/// anchored matches. Each returned tree still borrows its own source.
pub struct SyntaxSession<P: ParseIt> {
    parser: P,
    cache: SharedCache,
    last_tree: Option<usize>,
}

impl<P: ParseIt> SyntaxSession<P> {
    /// Start with a parser and an empty replay cache.
    pub fn new(parser: P) -> Self {
        Self {
            parser,
            cache: Rc::default(),
            last_tree: None,
        }
    }

    /// Parse a document and start a new revision history.
    pub fn parse<'src>(&mut self, source: &'src str) -> SyntaxTree<'src> {
        *self.cache.borrow_mut() = Cache::default();
        self.evaluate(source)
    }

    /// Apply one replacement in the previous tree's UTF-8 byte coordinates.
    ///
    /// Passing a tree from a different history starts fresh evaluation using
    /// that tree's source edit. An invalid replacement leaves the session intact.
    pub fn reparse<'src>(
        &mut self,
        previous: &SyntaxTree<'_>,
        source: &'src str,
        replaced: Span,
    ) -> Result<SyntaxTree<'src>, SyntaxEditError> {
        let same_history = self.last_tree == Some(previous.session_identity());
        previous.reparse_with(source, replaced, |source| {
            let mut cache = self.cache.borrow_mut();
            if same_history {
                cache.invalidate(replaced.start);
            } else {
                *cache = Cache::default();
            }
            drop(cache);
            self.evaluate(source)
        })
    }

    /// Counts of saved computations from the most recent revision.
    pub fn reuse(&self) -> SyntaxReuse {
        self.cache.borrow().reuse
    }

    fn evaluate<'src>(&mut self, source: &'src str) -> SyntaxTree<'src> {
        let tree = if P::Lexer::REPLAYABLE {
            let state = ParserState::with_syntax_cache(source, self.cache.clone());
            self.parser.syntax_in_session(&state)
        } else {
            self.parser.parse_syntax(source)
        };
        self.last_tree = Some(tree.session_identity());
        tree
    }
}

pub(crate) type SharedCache = Rc<RefCell<Cache>>;

#[derive(Default)]
pub(crate) struct Cache {
    lexical: Vec<(Arc<()>, FxHashMap<usize, MatchValue>)>,
    rules: FxHashMap<RuleKey, RuleValue>,
    // Entries are cumulative. Replaying a cursor also requires rebuilding
    // every earlier lexical event, including trivia and speculative reads.
    events: Vec<usize>,
    reuse: SyntaxReuse,
}

#[derive(Clone, Copy)]
struct MatchValue {
    observation: Observation,
    session: usize,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RuleKey {
    pub(super) id: usize,
    pub(super) token: usize,
    pub(super) depth: usize,
}

#[derive(Clone)]
pub(crate) struct RuleValue {
    pub(super) end: Checkpoint,
    pub(super) effects: ParseEffects,
}

impl Cache {
    fn invalidate(&mut self, start: usize) {
        for (_, entries) in &mut self.lexical {
            entries.retain(|_, found| found.observation.inspected <= start);
        }
        let events = &self.events;
        self.rules.retain(|_, result| {
            let examined = result.effects.inspected.max(result.end.index.0);
            examined
                .checked_sub(1)
                .and_then(|index| events.get(index))
                .is_some_and(|&end| end <= start)
        });
        self.events.clear();
        self.reuse = SyntaxReuse::default();
    }

    pub(crate) fn match_at(
        &mut self,
        id: &Arc<()>,
        start: usize,
        session: usize,
    ) -> Option<Observation> {
        let found = self
            .lexical
            .iter()
            .find(|(tag, _)| Arc::ptr_eq(tag, id))?
            .1
            .get(&start)?;
        self.reuse.lexer_matches += usize::from(found.session != session);
        Some(found.observation)
    }

    pub(crate) fn record_match(
        &mut self,
        id: &Arc<()>,
        start: usize,
        session: usize,
        observation: Observation,
    ) {
        let result = MatchValue {
            session,
            observation,
        };
        if let Some((_, entries)) = self
            .lexical
            .iter_mut()
            .find(|(tag, _)| Arc::ptr_eq(tag, id))
        {
            entries.insert(start, result);
        } else {
            self.lexical
                .push((id.clone(), FxHashMap::from_iter([(start, result)])));
        }
    }

    pub(crate) fn record_event(&mut self, inspected: usize) {
        let cumulative = inspected.max(self.events.last().copied().unwrap_or(0));
        self.events.push(cumulative);
    }

    pub(super) fn rule_at(&mut self, key: RuleKey, session: usize) -> Option<RuleValue> {
        let result = self.rules.get(&key)?;
        if result.end.session == session {
            // Per-invocation memoization handles repetition within a revision.
            return None;
        }
        let mut result = result.clone();
        result.end.session = session;
        self.reuse.parser_rules += 1;
        Some(result)
    }

    pub(super) fn record_rule(&mut self, key: RuleKey, result: RuleValue) {
        self.rules.insert(key, result);
    }
}
