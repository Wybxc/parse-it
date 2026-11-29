//! Memoization for recursive grammar rules.

mod derivation;
mod group;

pub use self::derivation::{Derivation, DerivationArena};

pub use self::group::{GroupMemo, RecursionGroup};

use std::{cell::RefCell, hash::Hash};

use rustc_hash::FxHashMap;

use crate::{
    effects::Environment, parser::ParseEffects, Checkpoint, Error, ErrorKind, Failure, LexIt,
    ParserState,
};

/// A generic table associating a parse value and end position with a start position.
pub struct Memo<P, T> {
    map: RefCell<FxHashMap<P, (T, P)>>,
}

impl<P, T> Default for Memo<P, T> {
    fn default() -> Self {
        Self {
            map: RefCell::new(FxHashMap::default()),
        }
    }
}

impl<P: Clone + Eq + Hash, T: Clone> Memo<P, T> {
    /// Read a cached value and its end position.
    pub fn get(&self, pos: &P) -> Option<(T, P)> {
        self.map.borrow().get(pos).cloned()
    }

    /// Record the result of parsing a position.
    pub fn insert(&self, pos: P, value: (T, P)) {
        self.map.borrow_mut().insert(pos, value);
    }
}

/// Memoize a successful handwritten parser with no observable parsing effects.
pub fn memorize<'src, L: LexIt, T: Clone>(
    state: &mut ParserState<'src, L>,
    memo: &Memo<Checkpoint, T>,
    parser: impl FnOnce(&mut ParserState<'src, L>) -> Result<T, Error>,
) -> Result<T, Error> {
    let start = state.cursor();
    if let Some((value, end)) = memo.get(&start) {
        state.advance_to_cursor(end);
        return Ok(value);
    }
    let mut fork = state.fork();
    let value = parser(&mut fork)?;
    memo.insert(start, (value.clone(), fork.cursor()));
    state.advance_to(&fork);
    Ok(value)
}

/// Run a handwritten directly left-recursive production in an input session.
///
/// Recursive calls should use this same table. Only matches that grow the
/// current seed produce another iteration. Rules should be free of side effects.
pub fn left_rec<'src, L: LexIt, T: Clone>(
    state: &mut ParserState<'src, L>,
    memo: &ParserMemo<T>,
    mut parser: impl FnMut(&mut ParserState<'src, L>) -> Result<T, Error>,
) -> Result<T, Error> {
    memo.parse(
        state,
        false,
        |fork| parser(fork).map_err(Failure::from),
        |_, err| Err(err),
    )
    .map_err(Failure::into_error)
}

/// A failure-only memo for repeated rules whose recognition has no opaque effects.
#[doc(hidden)]
#[derive(Default)]
pub struct FailureMemo {
    failures: RefCell<FxHashMap<(Checkpoint, usize), Error>>,
}

impl FailureMemo {
    pub fn parse<'src, L: LexIt, E: Environment, T>(
        &self,
        state: &mut ParserState<'src, L, E>,
        parse: impl FnOnce(&mut ParserState<'src, L, E>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if E::TRANSACTIONAL || state.is_recovering() || state.is_tracing() {
            return parse(state);
        }
        let key = state.memo_position();
        if let Some(error) = self.failures.borrow().get(&key).cloned() {
            return Err(Failure::Mismatch(error));
        }
        let result = parse(state);
        if let Err(Failure::Mismatch(error)) = &result {
            self.failures.borrow_mut().insert(key, error.clone());
        }
        result
    }
}

/// Memoizes matches and mismatches in effect-free check mode.
#[doc(hidden)]
#[derive(Default)]
pub struct CheckMemo {
    entries: RefCell<FxHashMap<(Checkpoint, usize, bool), CheckEntry>>,
}

#[derive(Clone)]
enum CheckEntry {
    Match {
        end: Checkpoint,
        effects: ParseEffects,
    },
    Mismatch {
        error: Error,
        inspected: usize,
    },
}

impl CheckMemo {
    pub fn parse<'src, L: LexIt, E: Environment>(
        &self,
        state: &mut ParserState<'src, L, E>,
        check: impl FnOnce(&mut ParserState<'src, L, E>) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        if E::TRANSACTIONAL || state.is_recovering() {
            return check(state);
        }
        let (position, depth) = state.memo_position();
        let key = (position, depth, state.is_tracing());
        if let Some(result) = self.entries.borrow().get(&key).cloned() {
            return match result {
                CheckEntry::Match { end, effects } => {
                    state.apply(end, effects);
                    Ok(())
                }
                CheckEntry::Mismatch { error, inspected } => {
                    state.replay_inspection(inspected);
                    Err(Failure::Mismatch(error))
                }
            };
        }
        let mut fork = state.fork();
        match check(&mut fork) {
            Ok(()) => {
                let end = fork.cursor();
                let effects = fork.take_effects();
                self.entries.borrow_mut().insert(
                    key,
                    CheckEntry::Match {
                        end,
                        effects: effects.clone(),
                    },
                );
                state.apply(end, effects);
                Ok(())
            }
            Err(failure) => {
                if let Failure::Mismatch(error) = &failure {
                    self.entries.borrow_mut().insert(
                        key,
                        CheckEntry::Mismatch {
                            error: error.clone(),
                            inspected: fork.inspection_extent(),
                        },
                    );
                }
                Err(failure)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    cursor: Checkpoint,
    recovering: bool,
    repair: usize,
}

impl Key {
    fn new<L: LexIt, E: Environment>(state: &ParserState<'_, L, E>) -> Self {
        Self {
            cursor: state.cursor(),
            recovering: state.is_recovering(),
            repair: state.repair_snapshot(),
        }
    }

    fn active_keys<L: LexIt, E: Environment>(
        self,
        state: &ParserState<'_, L, E>,
    ) -> impl Iterator<Item = Self> {
        let inherited = state.sees_recovering_seed().then_some(Self {
            recovering: true,
            ..self
        });
        std::iter::once(self).chain(inherited)
    }

    fn completed<L: LexIt, E: Environment>(self, state: &ParserState<'_, L, E>) -> FinishedKey {
        let (_, depth) = state.memo_position();
        (self, depth)
    }
}

type FinishedKey = (Key, usize);
type MemoResult<T> = Result<Parsed<T>, Failure>;

/// The typed seed and final-result table of a recursive rule.
#[doc(hidden)]
pub struct ParserMemo<T> {
    seeds: RefCell<FxHashMap<Key, Option<Parsed<T>>>>,
    finished: RefCell<FxHashMap<FinishedKey, MemoResult<T>>>,
}

#[derive(Clone)]
struct Parsed<T> {
    value: T,
    end: Checkpoint,
    effects: ParseEffects,
}

impl<T> Parsed<T> {
    fn apply<L: LexIt, E: Environment>(self, state: &mut ParserState<'_, L, E>) -> T {
        state.apply(self.end, self.effects);
        self.value
    }
}

fn can_cache<T, L: LexIt, E: Environment>(
    state: &ParserState<'_, L, E>,
    result: &MemoResult<T>,
) -> bool {
    !state.is_tracing()
        && !matches!(result, Err(failure) if failure.error().kind() == ErrorKind::ResourceLimit)
}

impl<T> Default for ParserMemo<T> {
    fn default() -> Self {
        Self {
            seeds: RefCell::new(FxHashMap::default()),
            finished: RefCell::new(FxHashMap::default()),
        }
    }
}

impl<T: Clone> ParserMemo<T> {
    #[doc(hidden)]
    pub fn parse<'src, L: LexIt, E: Environment>(
        &self,
        state: &mut ParserState<'src, L, E>,
        recovery_point: bool,
        mut parser: impl FnMut(&mut ParserState<'src, L, E>) -> Result<T, Failure>,
        recover: impl FnOnce(&mut ParserState<'src, L, E>, Failure) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        assert!(
            !E::TRANSACTIONAL,
            "memoized rules require a read-only environment"
        );
        let key = Key::new(state);
        let seeds = self.seeds.borrow();
        if let Some(seed) = key.active_keys(state).find_map(|key| seeds.get(&key)) {
            return seed
                .clone()
                .map(|parsed| parsed.apply(state))
                .ok_or_else(|| state.error().into());
        }
        drop(seeds);

        let finished = key.completed(state);
        if let Some(result) = self.finished.borrow().get(&finished).cloned() {
            return result.map(|parsed| parsed.apply(state));
        }

        let mut initial = state.rule_fork()?;
        initial.enter_seed_growth();
        self.seeds.borrow_mut().insert(key, None);
        let mut best: Option<Parsed<T>> = None;

        let failure = loop {
            let mut fork = initial.fork();
            let value = match parser(&mut fork) {
                Ok(value) => value,
                Err(failure) => {
                    let failure = fork.resolve(failure);
                    if !matches!(failure, Failure::Mismatch(_)) {
                        best = None;
                    }
                    break Some(failure);
                }
            };
            let end = fork.cursor();
            if best
                .as_ref()
                .is_some_and(|seed| end.token_index() <= seed.end.token_index())
            {
                break fork.take_effects().farthest.map(Failure::Mismatch);
            }
            let parsed = Parsed {
                value,
                end,
                effects: fork.take_effects(),
            };
            self.seeds.borrow_mut().insert(key, Some(parsed.clone()));
            best = Some(parsed);
        };

        let result = if let Some(mut parsed) = best {
            if let Some(Failure::Mismatch(error)) = failure {
                parsed.effects.note(error);
            }
            Ok(parsed)
        } else {
            let failure = failure.unwrap_or_else(|| state.error().into());
            let recovered = if state.is_recovering() && failure.can_synchronize() {
                recover(&mut initial, failure)
            } else {
                Err(if recovery_point && failure.can_synchronize() {
                    failure.with_recovery_point()
                } else {
                    failure
                })
            };
            recovered.map(|value| Parsed {
                value,
                end: initial.cursor(),
                effects: initial.take_effects(),
            })
        };

        self.seeds.borrow_mut().remove(&key);
        if can_cache(state, &result) {
            self.finished.borrow_mut().insert(finished, result.clone());
        }
        result.map(|parsed| parsed.apply(state))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use crate::CharLexer;

    use super::*;

    #[test]
    fn a_recursive_memo_hit_cannot_bypass_the_rule_depth_limit() {
        let table = ParserMemo::default();
        let mut input = ParserState::<CharLexer>::with_limits(
            "a",
            crate::ResourceLimits {
                max_rule_depth: 1,
                ..Default::default()
            },
        );
        let parse = |input: &mut ParserState<'_, CharLexer>| {
            table.parse(
                input,
                false,
                |state| state.parse_char('a').map_err(Failure::from),
                |_, failure| Err(failure),
            )
        };
        parse(&mut input.fork()).unwrap();
        let failure = input
            .rule(false, parse, |_, failure| Err(failure))
            .unwrap_err();
        assert_eq!(failure.error().kind(), ErrorKind::ResourceLimit);
    }

    #[test]
    fn check_tables_replay_the_position_and_diagnostic_hints() {
        let table = CheckMemo::default();
        let calls = Cell::new(0);
        let input = ParserState::<CharLexer>::new("é!");
        let check = |state: &mut ParserState<'_, CharLexer>| {
            calls.set(calls.get() + 1);
            state.parse_char('é')?;
            let hint = state.parse_char('x').unwrap_err();
            state.finish_growth(Failure::Mismatch(hint))
        };
        let mut first = input.fork();
        let mut second = input.fork();
        table.parse(&mut first, check).unwrap();
        table.parse(&mut second, check).unwrap();
        assert_eq!(first.cursor(), second.cursor());
        assert_eq!(
            first.require_end().unwrap_err(),
            second.require_end().unwrap_err()
        );
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn check_memo_replays_syntax_events_and_both_inspection_outcomes() {
        let success = CheckMemo::default();
        let mismatch = CheckMemo::default();
        let matches = Cell::new(0);
        let mismatches = Cell::new(0);
        let input = ParserState::<CharLexer>::new("é!");
        let tree = input.syntax_to_end_once(|state| {
            let try_match = |state: &mut ParserState<'_, CharLexer>| {
                state.syntax_rule("Item", |state| {
                    success.parse(state, |state| {
                        matches.set(matches.get() + 1);
                        state.look_ahead(|fork| {
                            fork.parse_char('é')?;
                            fork.parse_char('!').map_err(Failure::from)
                        })?;
                        state.parse_char('é').map(|_| ()).map_err(Failure::from)
                    })
                })
            };
            let probe = |state: &mut ParserState<'_, CharLexer>| {
                state.look_ahead_not(|fork| {
                    mismatch.parse(fork, |fork| {
                        mismatches.set(mismatches.get() + 1);
                        fork.parse_char('é')?;
                        fork.parse_char('?').map(|_| ()).map_err(Failure::from)
                    })
                })
            };
            state.look_ahead(try_match)?;
            state.look_ahead(probe)?;
            state.syntax_rule("Negative", probe)?;
            try_match(state)?;
            state.parse_char('!').map_err(Failure::from)
        });
        assert!(tree.is_complete());
        assert_eq!(matches.get(), 1);
        assert_eq!(mismatches.get(), 1);

        let [crate::SyntaxElement::Node(negative), crate::SyntaxElement::Node(item), crate::SyntaxElement::Token(_)] =
            tree.root().children()
        else {
            panic!("expected two committed rules and the final token");
        };
        assert_eq!(negative.kind(), "Negative");
        assert_eq!(negative.dependency().inspected.end.get(), 2);
        assert_eq!(item.kind(), "Item");
        assert_eq!(item.dependency().consumed.end.get(), 1);
        assert_eq!(item.dependency().inspected.end.get(), 2);
        assert!(matches!(item.children(), [crate::SyntaxElement::Token(_)]));
    }

    #[test]
    fn failure_tables_reuse_mismatches_only_in_the_same_session() {
        let table = FailureMemo::default();
        let calls = Cell::new(0);
        let mut input = ParserState::<CharLexer>::new("é");
        let parse = |input: &mut ParserState<'_, CharLexer>| {
            calls.set(calls.get() + 1);
            input.parse_char('x').map_err(Failure::from)
        };
        let first = table.parse(&mut input, parse);
        assert!(first.is_err());
        assert_eq!(table.parse(&mut input, parse), first);
        assert_eq!(calls.get(), 1);

        let mut other = ParserState::<CharLexer>::new("é");
        assert_eq!(table.parse(&mut other, parse), first);
        other.enable_recovery();
        assert_eq!(table.parse(&mut other, parse), first);
        assert_eq!(calls.get(), 3);
    }
}
