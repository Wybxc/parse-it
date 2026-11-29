use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{effects::Environment, Failure, LexIt, ParserState};

use super::{can_cache, FinishedKey, Key, MemoResult, Parsed};

/// Seed growth for a left-recursive component, including a single recursive rule.
#[doc(hidden)]
#[derive(Default)]
pub struct RecursionGroup {
    active: RefCell<FxHashMap<Key, Active>>,
    next_id: Cell<usize>,
}

struct Active {
    id: usize,
    demanded: Vec<bool>,
    count: usize,
}

#[doc(hidden)]
pub struct Growth<'a> {
    group: &'a RecursionGroup,
    key: Key,
    id: usize,
}

impl Growth<'_> {
    pub fn needs(&self, member: usize) -> bool {
        self.group.active.borrow()[&self.key]
            .demanded
            .get(member)
            .copied()
            .unwrap_or(true)
    }

    fn count(&self) -> usize {
        self.group.active.borrow()[&self.key].count
    }
}

impl RecursionGroup {
    pub fn is_active<L: LexIt, E: Environment>(&self, state: &ParserState<'_, L, E>) -> bool {
        let active = self.active.borrow();
        Key::new(state)
            .active_keys(state)
            .any(|key| active.contains_key(&key))
    }

    pub fn parse<'src, L: LexIt, E: Environment, T: Clone>(
        &self,
        state: &mut ParserState<'src, L, E>,
        member: usize,
        members: usize,
        memo: &GroupMemo<T>,
        grow: impl FnMut(&mut ParserState<'src, L, E>, &Growth<'_>) -> bool,
        cleanup: impl FnOnce(&Growth<'_>),
    ) -> Result<T, Failure> {
        self.run(state, (member, members, memo), grow, cleanup, |_, error| {
            Err(error)
        })
    }

    pub fn parse_single<'src, L: LexIt, E: Environment, T: Clone>(
        &self,
        state: &mut ParserState<'src, L, E>,
        memo: &GroupMemo<T>,
        recovery_point: bool,
        mut parser: impl FnMut(&mut ParserState<'src, L, E>) -> Result<T, Failure>,
        recover: impl FnOnce(&mut ParserState<'src, L, E>, Failure) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        self.run(
            state,
            (0, 1, memo),
            |state, growth| memo.grow(state, growth, &mut parser),
            |_| {},
            |state, failure| {
                if !failure.can_synchronize() {
                    return Err(failure);
                }
                if !state.is_recovering() {
                    return Err(if recovery_point {
                        failure.with_recovery_point()
                    } else {
                        failure
                    });
                }
                // Keep recovery at the same rule depth as a growth candidate.
                let mut fork = state.rule_fork()?;
                fork.enter_seed_growth();
                recover(&mut fork, failure).map(|value| Parsed {
                    value,
                    end: fork.cursor(),
                    effects: fork.take_effects(),
                })
            },
        )
    }

    fn run<'src, L: LexIt, E: Environment, T: Clone>(
        &self,
        state: &mut ParserState<'src, L, E>,
        (member, members, memo): (usize, usize, &GroupMemo<T>),
        mut grow: impl FnMut(&mut ParserState<'src, L, E>, &Growth<'_>) -> bool,
        cleanup: impl FnOnce(&Growth<'_>),
        on_failure: impl FnOnce(&mut ParserState<'src, L, E>, Failure) -> MemoResult<T>,
    ) -> Result<T, Failure> {
        assert!(
            !E::TRANSACTIONAL,
            "memoized rules require a read-only environment"
        );
        let key = Key::new(state);
        let mut active = self.active.borrow_mut();
        if let Some(active_key) = key.active_keys(state).find(|key| active.contains_key(key)) {
            let active = active.get_mut(&active_key).unwrap();
            if let Some(demanded) = active.demanded.get_mut(member) {
                if !*demanded {
                    *demanded = true;
                    active.count += 1;
                }
            }
            let id = active.id;
            return memo.replay(state, id);
        }
        drop(active);

        let finished = key.completed(state);
        if let Some(result) = memo.finished.borrow().get(&finished).cloned() {
            return result.map(|parsed| parsed.apply(state));
        }

        let id = self.next_id.get();
        self.next_id.set(id + 1);
        // The singleton has no demand tracking other than its entry rule.
        let demanded = if members == 1 {
            Vec::new()
        } else {
            let mut demanded = vec![false; members];
            demanded[member] = true;
            demanded
        };
        self.active.borrow_mut().insert(
            key,
            Active {
                id,
                demanded,
                count: 1,
            },
        );
        let growth = Growth {
            group: self,
            key,
            id,
        };
        while !memo.is_sealed(id) {
            let count = if members == 1 { 1 } else { growth.count() };
            if !grow(state, &growth) && (members == 1 || growth.count() == count) {
                break;
            }
        }
        let result = memo
            .seeds
            .borrow_mut()
            .remove(&id)
            .unwrap_or_else(|| Err(state.error().into()));
        let result = result.or_else(|failure| on_failure(state, failure));
        cleanup(&growth);
        self.active.borrow_mut().remove(&key);
        if can_cache(state, &result) {
            memo.finished.borrow_mut().insert(finished, result.clone());
        }
        result.map(|parsed| parsed.apply(state))
    }
}

/// Typed seeds and completed invocations of one rule in a recursive component.
#[doc(hidden)]
pub struct GroupMemo<T> {
    seeds: RefCell<FxHashMap<usize, MemoResult<T>>>,
    finished: RefCell<FxHashMap<FinishedKey, MemoResult<T>>>,
}

impl<T> Default for GroupMemo<T> {
    fn default() -> Self {
        Self {
            seeds: RefCell::new(FxHashMap::default()),
            finished: RefCell::new(FxHashMap::default()),
        }
    }
}

impl<T: Clone> GroupMemo<T> {
    fn replay<L: LexIt, E: Environment>(
        &self,
        state: &mut ParserState<'_, L, E>,
        id: usize,
    ) -> Result<T, Failure> {
        if let Some(result) = self.seeds.borrow().get(&id).cloned() {
            return match result {
                Err(Failure::Mismatch(_)) => Err(state.error().into()),
                other => other.map(|parsed| parsed.apply(state)),
            };
        }
        Err(state.error().into())
    }

    pub fn grow<'src, L: LexIt, E: Environment>(
        &self,
        state: &mut ParserState<'src, L, E>,
        growth: &Growth<'_>,
        parser: impl FnOnce(&mut ParserState<'src, L, E>) -> Result<T, Failure>,
    ) -> bool {
        let id = growth.id;
        if self.is_sealed(id) {
            return false;
        }

        let mut fork = match state.rule_fork() {
            Ok(fork) => fork,
            Err(failure) => {
                self.seeds.borrow_mut().insert(id, Err(failure));
                return true;
            }
        };
        fork.enter_seed_growth();
        let result = parser(&mut fork).map_err(|failure| fork.resolve(failure));
        let mut seeds = self.seeds.borrow_mut();
        match result {
            Ok(value) => {
                let end = fork.cursor();
                let mut effects = fork.take_effects();
                if let Some(Ok(seed)) = seeds.get_mut(&id) {
                    if seed.end.token_index() >= end.token_index() {
                        if let Some(error) = effects.farthest.take() {
                            seed.effects.note(error);
                        }
                        return false;
                    }
                }
                seeds.insert(
                    id,
                    Ok(Parsed {
                        value,
                        end,
                        effects,
                    }),
                );
                true
            }
            Err(Failure::Mismatch(error)) => {
                match seeds.remove(&id) {
                    Some(Ok(mut seed)) => {
                        seed.effects.note(error);
                        seeds.insert(id, Ok(seed));
                    }
                    Some(Err(Failure::Mismatch(previous))) => {
                        seeds.insert(id, Err(Failure::Mismatch(previous.merge(error))));
                    }
                    _ => {
                        seeds.insert(id, Err(Failure::Mismatch(error)));
                    }
                }
                false
            }
            Err(failure) => {
                seeds.insert(id, Err(failure));
                true
            }
        }
    }

    fn is_sealed(&self, id: usize) -> bool {
        matches!(
            self.seeds.borrow().get(&id),
            Some(Err(Failure::Fatal(_) | Failure::Committed { .. }))
        )
    }

    pub fn clear(&self, growth: &Growth<'_>) {
        self.seeds.borrow_mut().remove(&growth.id);
    }
}
