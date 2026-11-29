use std::{cell::RefCell, sync::Arc};

use regex_automata::{
    dfa::{dense, Automaton, StartKind},
    Anchored, Input, MatchKind,
};

use super::{Configuration, LexerMemo, Observation, RECORD_AFTER_BYTES};

pub(super) struct DenseMatcher {
    dfa: Machine,
    overrun: RefCell<Vec<Configuration>>,
    #[cfg(test)]
    work: std::cell::Cell<usize>,
}

enum Machine {
    Owned(Box<dense::DFA<Vec<u32>>>),
    Embedded(Box<dense::DFA<&'static [u32]>>),
}

impl DenseMatcher {
    pub(super) fn new(patterns: &[&str]) -> Option<Self> {
        let config = dense::Config::new()
            .start_kind(StartKind::Anchored)
            .match_kind(MatchKind::All)
            .dfa_size_limit(Some(1024 * 1024))
            .determinize_size_limit(Some(4 * 1024 * 1024));
        let dfa = dense::Builder::new()
            .configure(config)
            .build_many(patterns)
            .ok()?;
        Some(Self::with_machine(Machine::Owned(Box::new(dfa))))
    }

    pub(super) fn from_embedded(patterns: usize, bytes: &'static [u8]) -> Option<Self> {
        let (dfa, read) = dense::DFA::from_bytes(bytes).ok()?;
        if read != bytes.len()
            || dfa.pattern_len() != patterns
            || dfa.start_kind() != StartKind::Anchored
        {
            return None;
        }
        Some(Self::with_machine(Machine::Embedded(Box::new(dfa))))
    }

    fn with_machine(dfa: Machine) -> Self {
        Self {
            dfa,
            overrun: RefCell::default(),
            #[cfg(test)]
            work: std::cell::Cell::new(0),
        }
    }

    #[cfg(test)]
    pub(super) fn work(&self) -> usize {
        self.work.get()
    }

    pub(super) fn search(
        &self,
        source: &str,
        start: usize,
        id: &Arc<()>,
        memo: &mut LexerMemo,
    ) -> Observation {
        match &self.dfa {
            Machine::Owned(dfa) => self.observe(dfa.as_ref(), source, start, id, memo),
            Machine::Embedded(dfa) => self.observe(dfa.as_ref(), source, start, id, memo),
        }
    }

    fn observe(
        &self,
        dfa: &impl Automaton,
        source: &str,
        start: usize,
        id: &Arc<()>,
        memo: &mut LexerMemo,
    ) -> Observation {
        let input = Input::new(source).range(start..).anchored(Anchored::Yes);
        let mut state = dfa
            .start_state_forward(&input)
            .expect("configured anchored start");
        let mut best = None;
        let bytes = source.as_bytes();
        let mut inspected = start;
        let overrun = &mut *self.overrun.borrow_mut();
        overrun.clear();
        let known = memo.failures(id);

        // regex-automata reports the match for offset i after taking the
        // transition on byte i (or the special end-of-input transition).
        for offset in start..=bytes.len() {
            if let Some(previous) = known.and_then(|known| known.get(&(offset, state))) {
                inspected = inspected.max(*previous);
                break;
            }
            #[cfg(test)]
            self.work.set(self.work.get() + 1);
            let next = if let Some(&byte) = bytes.get(offset) {
                dfa.next_state(state, byte)
            } else {
                dfa.next_eoi_state(state)
            };
            inspected = inspected.max(offset + 1);
            if dfa.is_match_state(next) && source.is_char_boundary(offset) {
                best = Some((next, offset));
                overrun.clear();
            } else if offset - best.map_or(start, |(_, end)| end) >= RECORD_AFTER_BYTES {
                overrun.push((offset, state));
            }
            if dfa.is_dead_state(next) {
                break;
            }
            state = next;
        }

        memo.record(id, overrun, inspected);
        Observation {
            // Earlier endpoints cannot win. Resolve declaration order only
            // at the final accepting state, including after a cached overrun.
            selected: best.map(|(state, end)| {
                let pattern = (0..dfa.match_len(state))
                    .map(|index| dfa.match_pattern(state, index))
                    .min()
                    .expect("a match state accepts a pattern");
                (pattern, end)
            }),
            inspected,
        }
    }
}
