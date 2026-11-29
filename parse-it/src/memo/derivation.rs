use std::{cell::RefCell, rc::Rc};

type Expand<'src, T> = dyn Fn(&mut Tasks<'src>, Value<T>) + 'src;

/// A selected derivation whose Rust value can be built without cloning it.
#[doc(hidden)]
pub struct Derivation<'src, T>(Rc<Expand<'src, T>>);

impl<T> Clone for Derivation<'_, T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

trait ArenaEntry {}
impl<T> ArenaEntry for T {}

/// Keep earlier derivations alive while discarding later ones.
#[doc(hidden)]
#[derive(Default)]
pub struct DerivationArena<'src>(RefCell<Vec<Rc<dyn ArenaEntry + 'src>>>);

impl Drop for DerivationArena<'_> {
    fn drop(&mut self) {
        // Parents enter the arena after their children. Dropping in reverse
        // releases an abandoned seed of arbitrary depth without recursion.
        let entries = self.0.get_mut();
        while entries.pop().is_some() {}
    }
}

/// Deferred AST work represented as an explicit stack.
#[doc(hidden)]
#[derive(Default)]
pub struct Tasks<'src>(Vec<Job<'src>>);

/// One pending operation in the construction stack.
#[doc(hidden)]
pub struct Job<'src>(Box<dyn FnOnce(&mut Tasks<'src>) + 'src>);

/// An owned value produced by one occurrence of a derivation.
#[doc(hidden)]
pub struct Value<T>(Rc<RefCell<Option<T>>>);

impl<'src> Tasks<'src> {
    pub fn push(&mut self, job: Job<'src>) {
        self.0.push(job);
    }

    pub fn finish(&mut self, action: impl FnOnce() + 'src) {
        self.push(Job(Box::new(move |_| action())));
    }
}

impl<T> Value<T> {
    /// Deliver the independently constructed value for this occurrence.
    pub fn store(self, value: T) {
        *self.0.borrow_mut() = Some(value);
    }

    pub fn take(&self) -> T {
        self.0
            .borrow_mut()
            .take()
            .expect("child derivation scheduled first")
    }
}

impl<'src, T: 'src> Derivation<'src, T> {
    pub fn new(
        arena: &DerivationArena<'src>,
        expand: impl Fn(&mut Tasks<'src>, Value<T>) + 'src,
    ) -> Self {
        let expand = Rc::new(expand);
        arena.0.borrow_mut().push(expand.clone());
        Self(expand)
    }

    pub fn copied(arena: &DerivationArena<'src>, value: T) -> Self
    where
        T: Copy,
    {
        Self::new(arena, move |_, finish| finish.store(value))
    }

    pub fn map<U: 'src>(
        self,
        arena: &DerivationArena<'src>,
        convert: impl Fn(T) -> U + Copy + 'src,
    ) -> Derivation<'src, U> {
        Derivation::new(arena, move |tasks, finish| {
            let (value, job) = self.job();
            tasks.finish(move || finish.store(convert(value.take())));
            tasks.push(job);
        })
    }

    pub fn optional(
        arena: &DerivationArena<'src>,
        child: Option<Self>,
    ) -> Derivation<'src, Option<T>> {
        match child {
            Some(child) => child.map(arena, Some),
            None => Derivation::new(arena, |_, finish| finish.store(None)),
        }
    }

    pub fn repeated(
        arena: &DerivationArena<'src>,
        children: Vec<Self>,
    ) -> Derivation<'src, Vec<T>> {
        Derivation::new(arena, move |tasks, finish| {
            let (values, jobs): (Vec<_>, Vec<_>) = children.iter().map(Self::job).unzip();
            tasks.finish(move || {
                finish.store(values.into_iter().map(|value| value.take()).collect())
            });
            for job in jobs.into_iter().rev() {
                tasks.push(job);
            }
        })
    }

    pub fn job(&self) -> (Value<T>, Job<'src>) {
        let value = Rc::new(RefCell::new(None));
        let result = value.clone();
        let expand = self.0.clone();
        let job = Job(Box::new(move |tasks| {
            expand(tasks, Value(result));
        }));
        (Value(value), job)
    }

    pub fn build(self) -> T {
        let (value, job) = self.job();
        let mut tasks = Tasks(vec![job]);
        while let Some(job) = tasks.0.pop() {
            job.0(&mut tasks);
        }
        value.take()
    }
}
