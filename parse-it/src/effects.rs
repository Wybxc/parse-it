//! State and transaction policies for grammar sessions.

use std::{
    cell::RefCell,
    hash::Hash,
    ops::{Deref, DerefMut},
    rc::Rc,
};

/// A mutable value that can participate in nested speculative parsing.
///
/// Marks must be completed in last-in, first-out order. Committing an inner
/// mark leaves enough information to roll back any enclosing mark.
pub trait TransactionalState {
    /// The checkpoint needed to complete an active transaction.
    type Mark;

    /// Open a nested transaction.
    fn checkpoint(&mut self) -> Self::Mark;

    /// Undo changes made since the mark.
    fn rollback(&mut self, mark: Self::Mark);

    /// Keep changes made since the mark.
    fn commit(&mut self, mark: Self::Mark);
}

impl TransactionalState for () {
    type Mark = ();

    fn checkpoint(&mut self) {}
    fn rollback(&mut self, _: ()) {}
    fn commit(&mut self, _: ()) {}
}

/// Transactional state whose contents can change which productions match.
pub trait RecognitionState: TransactionalState {
    /// A stable identity for a snapshot of recognition-relevant contents.
    type Snapshot: Eq + Hash;

    /// Identify the current contents.
    fn snapshot(&self) -> Self::Snapshot;
}

impl RecognitionState for () {
    type Snapshot = ();

    fn snapshot(&self) {}
}

/// Mutable construction state that keeps speculative changes.
///
/// This policy is useful for interners that can retain unused entries.
#[derive(Debug, Clone, Default)]
pub struct SimpleState<T>(pub T);

impl<T> TransactionalState for SimpleState<T> {
    type Mark = ();

    fn checkpoint(&mut self) {}
    fn rollback(&mut self, _: ()) {}
    fn commit(&mut self, _: ()) {}
}

impl<T> Deref for SimpleState<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for SimpleState<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// State that clones its contents at each checkpoint.
#[derive(Debug, Clone, Default)]
pub struct CloneState<T>(pub T);

impl<T: Clone> TransactionalState for CloneState<T> {
    type Mark = T;

    fn checkpoint(&mut self) -> T {
        self.0.clone()
    }
    fn rollback(&mut self, mark: T) {
        self.0 = mark;
    }
    fn commit(&mut self, _: T) {}
}

impl<T: Clone + Eq + Hash> RecognitionState for CloneState<T> {
    type Snapshot = T;

    fn snapshot(&self) -> T {
        self.0.clone()
    }
}

impl<T> Deref for CloneState<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for CloneState<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// An append-only state that rolls back by truncating appended values.
#[derive(Debug, Clone)]
pub struct TruncateState<T> {
    values: Vec<T>,
}

impl<T> Default for TruncateState<T> {
    fn default() -> Self {
        Self { values: Vec::new() }
    }
}

impl<T> TruncateState<T> {
    /// Add a value.
    pub fn push(&mut self, value: T) {
        self.values.push(value);
    }

    /// Read the values accepted so far, including active transactions.
    pub fn as_slice(&self) -> &[T] {
        &self.values
    }

    /// Take ownership of the accumulated values.
    pub fn into_vec(self) -> Vec<T> {
        self.values
    }
}

impl<T> TransactionalState for TruncateState<T> {
    type Mark = usize;

    fn checkpoint(&mut self) -> usize {
        self.values.len()
    }
    fn rollback(&mut self, mark: usize) {
        self.values.truncate(mark);
    }
    fn commit(&mut self, _: usize) {}
}

type StateAction<'state, T> = Box<dyn FnOnce(&mut T) + 'state>;

/// State that records undo operations instead of cloning its contents.
pub struct JournalState<'state, T> {
    value: T,
    undo: Vec<StateAction<'state, T>>,
    depth: usize,
}

impl<'state, T> JournalState<'state, T> {
    /// Start with the given value.
    pub fn new(value: T) -> Self {
        Self {
            value,
            undo: Vec::new(),
            depth: 0,
        }
    }

    /// Read the current value.
    pub fn get(&self) -> &T {
        &self.value
    }

    /// Apply a change and retain an undo operation while a transaction is active.
    pub fn edit(&mut self, apply: impl FnOnce(&mut T), undo: impl FnOnce(&mut T) + 'state) {
        apply(&mut self.value);
        if self.depth != 0 {
            self.undo.push(Box::new(undo));
        }
    }
}

impl<T> TransactionalState for JournalState<'_, T> {
    type Mark = (usize, usize);

    fn checkpoint(&mut self) -> Self::Mark {
        self.depth += 1;
        (self.depth, self.undo.len())
    }

    fn rollback(&mut self, (depth, length): Self::Mark) {
        assert_eq!(
            self.depth, depth,
            "state transactions must complete in order"
        );
        while self.undo.len() > length {
            self.undo.pop().unwrap()(&mut self.value);
        }
        self.depth -= 1;
    }

    fn commit(&mut self, (depth, _): Self::Mark) {
        assert_eq!(
            self.depth, depth,
            "state transactions must complete in order"
        );
        self.depth -= 1;
        if self.depth == 0 {
            self.undo.clear();
        }
    }
}

/// State that applies deferred actions only on the outermost successful commit.
pub struct DeferredState<'state, T> {
    value: T,
    pending: Vec<StateAction<'state, T>>,
    depth: usize,
}

impl<'state, T> DeferredState<'state, T> {
    /// Start with the given value.
    pub fn new(value: T) -> Self {
        Self {
            value,
            pending: Vec::new(),
            depth: 0,
        }
    }

    /// Read the value as of the last complete transaction.
    pub fn get(&self) -> &T {
        &self.value
    }

    /// Queue a change. Outside a transaction the change runs immediately.
    pub fn defer(&mut self, action: impl FnOnce(&mut T) + 'state) {
        if self.depth == 0 {
            action(&mut self.value);
        } else {
            self.pending.push(Box::new(action));
        }
    }
}

impl<T> TransactionalState for DeferredState<'_, T> {
    type Mark = (usize, usize);

    fn checkpoint(&mut self) -> Self::Mark {
        self.depth += 1;
        (self.depth, self.pending.len())
    }

    fn rollback(&mut self, (depth, length): Self::Mark) {
        assert_eq!(
            self.depth, depth,
            "state transactions must complete in order"
        );
        self.pending.truncate(length);
        self.depth -= 1;
    }

    fn commit(&mut self, (depth, _): Self::Mark) {
        assert_eq!(
            self.depth, depth,
            "state transactions must complete in order"
        );
        self.depth -= 1;
        if self.depth == 0 {
            for action in self.pending.drain(..) {
                action(&mut self.value);
            }
        }
    }
}

#[doc(hidden)]
pub trait Environment: Clone {
    type Mark;
    const TRANSACTIONAL: bool;

    fn checkpoint(&self) -> Self::Mark;
    fn rollback(&self, mark: Self::Mark);
    fn commit(&self, mark: Self::Mark);
}

impl Environment for () {
    type Mark = ();
    const TRANSACTIONAL: bool = false;

    fn checkpoint(&self) {}
    fn rollback(&self, _: ()) {}
    fn commit(&self, _: ()) {}
}

#[doc(hidden)]
pub enum EffectSlot<'env, T> {
    Borrowed(&'env mut T),
    Owned(T),
}

impl<T> EffectSlot<'_, T> {
    fn get_mut(&mut self) -> &mut T {
        match self {
            Self::Borrowed(value) => value,
            Self::Owned(value) => value,
        }
    }
}

struct Mutable<'env, S, R> {
    state: EffectSlot<'env, S>,
    recognition: EffectSlot<'env, R>,
}

#[doc(hidden)]
pub struct Managed<'env, C, S, R, const TRACK: bool> {
    context: &'env C,
    mutable: Rc<RefCell<Mutable<'env, S, R>>>,
}

impl<'env, C, S, R, const TRACK: bool> Managed<'env, C, S, R, TRACK> {
    pub fn new(context: &'env C, state: &'env mut S, recognition: &'env mut R) -> Self {
        Self::with_slots(
            context,
            EffectSlot::Borrowed(state),
            EffectSlot::Borrowed(recognition),
        )
    }

    pub fn with_slots(
        context: &'env C,
        state: EffectSlot<'env, S>,
        recognition: EffectSlot<'env, R>,
    ) -> Self {
        Self {
            context,
            mutable: Rc::new(RefCell::new(Mutable { state, recognition })),
        }
    }

    pub fn with<T>(&self, action: impl FnOnce(&C, &mut S, &mut R) -> T) -> T {
        let mut guard = self.mutable.borrow_mut();
        let Mutable { state, recognition } = &mut *guard;
        action(self.context, state.get_mut(), recognition.get_mut())
    }
}

impl<C, S, R, const TRACK: bool> Clone for Managed<'_, C, S, R, TRACK> {
    fn clone(&self) -> Self {
        Self {
            context: self.context,
            mutable: self.mutable.clone(),
        }
    }
}

impl<C, S: TransactionalState, R: RecognitionState, const TRACK: bool> Environment
    for Managed<'_, C, S, R, TRACK>
{
    type Mark = Option<(S::Mark, R::Mark)>;
    const TRANSACTIONAL: bool = TRACK;

    fn checkpoint(&self) -> Self::Mark {
        TRACK.then(|| {
            self.with(|_, state, recognition| (state.checkpoint(), recognition.checkpoint()))
        })
    }

    fn rollback(&self, mark: Self::Mark) {
        if let Some((state_mark, recognition_mark)) = mark {
            self.with(|_, state, recognition| {
                recognition.rollback(recognition_mark);
                state.rollback(state_mark);
            });
        }
    }

    fn commit(&self, mark: Self::Mark) {
        if let Some((state_mark, recognition_mark)) = mark {
            self.with(|_, state, recognition| {
                recognition.commit(recognition_mark);
                state.commit(state_mark);
            });
        }
    }
}
