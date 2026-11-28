use std::cell::{Cell, RefCell};

use rustc_hash::FxHashMap;

use crate::{effects::Environment, ErrorKind, Failure, LexIt, ParserState};

use super::{Key, Parsed};

/// Growth shared by the mutually left-recursive rules of one component.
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
        self.group.active.borrow()[&self.key].demanded[member]
    }

    fn count(&self) -> usize {
        self.group.active.borrow()[&self.key].count
    }
}

fn key<L: LexIt, E: Environment>(state: &ParserState<'_, L, E>) -> Key {
    (
        state.cursor(),
        state.is_recovering(),
        state.repair_snapshot(),
    )
}

impl RecursionGroup {
    pub fn is_active<L: LexIt, E: Environment>(&self, state: &ParserState<'_, L, E>) -> bool {
        self.active.borrow().contains_key(&key(state))
    }

    pub fn parse<'src, L: LexIt, E: Environment, T: Clone>(
        &self,
        state: &mut ParserState<'src, L, E>,
        member: usize,
        members: usize,
        memo: &GroupMemo<T>,
        mut grow: impl FnMut(&mut ParserState<'src, L, E>, &Growth<'_>) -> bool,
        cleanup: impl FnOnce(&Growth<'_>),
    ) -> Result<T, Failure> {
        assert!(
            !E::TRANSACTIONAL,
            "memoized rules require a read-only environment"
        );
        let key = key(state);
        if let Some(active) = self.active.borrow_mut().get_mut(&key) {
            if !active.demanded[member] {
                active.demanded[member] = true;
                active.count += 1;
            }
            return memo.replay(state, active.id);
        }

        if let Some(result) = memo.finished.borrow().get(&key).cloned() {
            return apply(state, result);
        }

        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let mut demanded = vec![false; members];
        demanded[member] = true;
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
            let count = growth.count();
            if !grow(state, &growth) && growth.count() == count {
                break;
            }
        }
        let result = memo
            .seeds
            .borrow_mut()
            .remove(&id)
            .unwrap_or_else(|| Err(state.error().into()));
        cleanup(&growth);
        self.active.borrow_mut().remove(&key);
        if !state.is_tracing()
            && !matches!(&result, Err(failure) if failure.error().kind() == ErrorKind::ResourceLimit)
        {
            memo.finished.borrow_mut().insert(key, result.clone());
        }
        apply(state, result)
    }
}

/// Typed seeds and completed invocations of one rule in a recursive component.
#[doc(hidden)]
pub struct GroupMemo<T> {
    seeds: RefCell<FxHashMap<usize, Result<Parsed<T>, Failure>>>,
    finished: RefCell<FxHashMap<Key, Result<Parsed<T>, Failure>>>,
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
                other => apply(state, other),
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

fn apply<L: LexIt, E: Environment, T>(
    state: &mut ParserState<'_, L, E>,
    result: Result<Parsed<T>, Failure>,
) -> Result<T, Failure> {
    let parsed = result?;
    state.apply(parsed.end, parsed.effects);
    Ok(parsed.value)
}
