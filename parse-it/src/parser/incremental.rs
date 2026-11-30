//! Cross-revision replay of anchored matches and strict, effect-free rules.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use rustc_hash::FxHashMap;

use crate::{lexer::Observation, LexIt, ParseIt, Span, SyntaxEditError, SyntaxTree};

use super::{
    syntax::{Anchor, Event, Fragment},
    Checkpoint, ParseEffects, ParserState, TokenIndex,
};

/// Reused computations during the last successful syntax-session update.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyntaxReuse {
    /// Anchored lexer selections reused from an earlier source revision.
    pub lexer_matches: usize,
    /// Strict rule evaluations reused from an earlier source revision.
    pub parser_rules: usize,
}

/// An editor session that can reuse computations across source edits.
///
/// Experimental in 0.4. Reuse eligibility and statistics may change.
///
/// Generated ordinary parsers record strict rule results when their
/// recognition effects allow replay. With [crate::CharLexer], an unchanged
/// suffix can also retain position-adjusted rule results. Restartable lexers
/// may preserve anchored matches before an edit. Each tree borrows its source.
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
                let relocation = P::Lexer::RELOCATABLE_CHAR_EVENTS
                    .then(|| CharacterEdit::new(previous.source(), source, replaced));
                cache.invalidate(replaced.start, relocation);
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
            let state = ParserState::with_syntax_cache(
                source,
                self.parser.resource_limits(),
                self.cache.clone(),
            );
            self.parser.syntax_in_session(&state)
        } else {
            self.parser.parse_syntax(source)
        };
        let revision = tree.session_identity();
        if P::Lexer::RELOCATABLE_CHAR_EVENTS {
            // Keeping an unvisited document root after every prefix insertion
            // would retain a full historical trace for each edit.
            self.cache
                .borrow_mut()
                .rules
                .retain(|_, result| result.end.session == revision);
        }
        self.last_tree = Some(revision);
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
    pub(super) start_offset: usize,
    pub(super) end: Checkpoint,
    pub(super) effects: ParseEffects,
    pub(super) fragment: Option<Fragment>,
}

#[derive(Clone, Copy)]
struct CharacterEdit {
    old_end: usize,
    new_end: usize,
    removed: usize,
    inserted: usize,
}

impl CharacterEdit {
    // Called after the edit, including the unchanged prefix and suffix, has
    // been validated by the tree API.
    fn new(old: &str, new: &str, replaced: Span) -> Self {
        let new_end = new.len() - (old.len() - replaced.end);
        Self {
            old_end: replaced.end,
            new_end,
            removed: old[replaced.start..replaced.end].chars().count(),
            inserted: new[replaced.start..new_end].chars().count(),
        }
    }

    fn byte(self, byte: usize) -> Option<usize> {
        byte.checked_sub(self.old_end)?.checked_add(self.new_end)
    }

    fn token(self, index: usize) -> Option<usize> {
        index.checked_sub(self.removed)?.checked_add(self.inserted)
    }

    fn span(self, span: Span) -> Option<Span> {
        Some(Span {
            start: self.byte(span.start)?,
            end: self.byte(span.end)?,
        })
    }
}

impl RuleValue {
    fn relocate(&mut self, key: &mut RuleKey, edit: CharacterEdit) -> Option<()> {
        self.start_offset = edit.byte(self.start_offset)?;
        key.token = edit.token(key.token)?;
        self.end.offset = edit.byte(self.end.offset)?;
        self.end.index = TokenIndex(edit.token(self.end.index.0)?);
        let effects = &mut self.effects;
        if effects.insertion.is_some() || !effects.recovered.is_empty() {
            return None;
        }
        effects.inspected = edit.token(effects.inspected)?;
        if let Some(error) = &mut effects.farthest {
            error.relocate_plain(|span| edit.span(span), |index| edit.token(index))?;
        }
        if let Some(fragment) = &mut self.fragment {
            fragment.anchor = Anchor {
                byte: self.start_offset,
                token: TokenIndex(key.token),
            };
        }
        for event in &mut effects.events {
            match event {
                Event::Start(_) => {}
                Event::Finish(dependencies) => {
                    for range in [&mut dependencies.consumed, &mut dependencies.inspected] {
                        range.start = TokenIndex(edit.token(range.start.0)?);
                        range.end = TokenIndex(edit.token(range.end.0)?);
                    }
                }
                Event::Token(token) => {
                    token.span = edit.span(token.span)?;
                    if let Some(index) = &mut token.index {
                        *index = TokenIndex(edit.token(index.0)?);
                    }
                }
                Event::Fragment(fragment) => {
                    fragment.anchor.byte = edit.byte(fragment.anchor.byte)?;
                    fragment.anchor.token = TokenIndex(edit.token(fragment.anchor.token.0)?);
                }
                Event::Error(_) => return None,
            }
        }
        Some(())
    }
}

impl Cache {
    fn invalidate(&mut self, start: usize, relocation: Option<CharacterEdit>) {
        for (_, entries) in &mut self.lexical {
            entries.retain(|_, found| found.observation.inspected <= start);
        }
        let events = &self.events;
        let unchanged_prefix = |result: &RuleValue| {
            let examined = result.effects.inspected.max(result.end.index.0);
            examined
                .checked_sub(1)
                .and_then(|index| events.get(index))
                .is_some_and(|&end| end <= start)
        };
        if let Some(edit) = relocation {
            let mut shifted = Vec::new();
            self.rules.retain(|key, result| {
                if unchanged_prefix(result) {
                    return true;
                }
                let mut key = *key;
                if result.relocate(&mut key, edit).is_some() {
                    let value = RuleValue {
                        start_offset: result.start_offset,
                        end: result.end,
                        effects: std::mem::take(&mut result.effects),
                        fragment: result.fragment.take(),
                    };
                    shifted.push((key, value));
                }
                false
            });
            self.rules.extend(shifted);
        } else {
            self.rules.retain(|_, result| unchanged_prefix(result));
        }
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
        let result = self.rules.get_mut(&key)?;
        if result.end.session == session {
            // Per-invocation memoization handles repetition within a revision.
            return None;
        }
        result.end.session = session;
        self.reuse.parser_rules += 1;
        Some(result.clone())
    }

    pub(super) fn record_rule(&mut self, key: RuleKey, result: RuleValue) {
        self.rules.insert(key, result);
    }
}
