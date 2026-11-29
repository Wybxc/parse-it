mod dense;

use std::{cell::RefCell, mem, sync::Arc};

use regex_automata::{
    nfa::thompson::{State, NFA},
    util::primitives::StateID,
    Anchored, Input, PatternID,
};

use rustc_hash::FxHashMap;

use self::dense::DenseMatcher;

use super::Regex;

/// Compiled rules used by generated lexers.
#[doc(hidden)]
pub struct RuleMatcher {
    backend: Backend,
    id: Arc<()>,
}

enum Backend {
    Ordered(Regex),
    Dense(DenseMatcher),
    Nfa(LongestMatcher),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Observation {
    pub(crate) selected: Option<(PatternID, usize)>,
    pub(crate) inspected: usize,
}

/// Alignment for generated serialized dense automata.
#[doc(hidden)]
#[repr(align(4))]
pub struct AlignedDfa<const N: usize>(pub [u8; N]);

impl RuleMatcher {
    pub fn new(patterns: &[&str], longest: bool) -> Result<Self, String> {
        let backend = if longest {
            if let Some(dfa) = DenseMatcher::new(patterns) {
                Backend::Dense(dfa)
            } else {
                Backend::Nfa(LongestMatcher::new(patterns)?)
            }
        } else {
            Backend::Ordered(Regex::new_many(patterns).map_err(|error| error.to_string())?)
        };
        Ok(Self {
            backend,
            id: Arc::new(()),
        })
    }

    /// Build the Thompson reference backend for longest matching.
    #[doc(hidden)]
    pub fn nfa(patterns: &[&str]) -> Result<Self, String> {
        Ok(Self {
            backend: Backend::Nfa(LongestMatcher::new(patterns)?),
            id: Arc::new(()),
        })
    }

    /// Validate an embedded DFA before selecting it as the first backend.
    #[doc(hidden)]
    pub fn from_embedded(patterns: &[&str], bytes: &'static [u8]) -> Result<Self, String> {
        if let Some(dfa) = DenseMatcher::from_embedded(patterns.len(), bytes) {
            Ok(Self {
                backend: Backend::Dense(dfa),
                id: Arc::new(()),
            })
        } else {
            Self::nfa(patterns)
        }
    }

    pub(super) fn id(&self) -> &Arc<()> {
        &self.id
    }

    pub(super) fn search(&self, source: &str, from: usize, memo: &mut LexerMemo) -> Observation {
        match &self.backend {
            Backend::Ordered(regex) => {
                let input = Input::new(source).range(from..).anchored(Anchored::Yes);
                Observation {
                    selected: regex.search_half(&input).map(|m| (m.pattern(), m.offset())),
                    inspected: source.len() + 1,
                }
            }
            Backend::Dense(matcher) => matcher.search(source, from, &self.id, memo),
            Backend::Nfa(matcher) => matcher.observe(source, from, &self.id, Some(memo)),
        }
    }
}

type Configuration = (usize, StateID);

#[derive(Default)]
pub(super) struct LexerMemo {
    // Matchers may share a lexer session through sublexer calls and modes.
    // The tag is held for the life of this table, so it cannot be reused.
    by_matcher: Vec<(Arc<()>, FxHashMap<Configuration, usize>)>,
}

impl LexerMemo {
    fn failures(&self, matcher: &Arc<()>) -> Option<&FxHashMap<Configuration, usize>> {
        self.by_matcher
            .iter()
            .find(|(tag, _)| Arc::ptr_eq(tag, matcher))
            .map(|(_, rows)| rows)
    }

    fn record(&mut self, matcher: &Arc<()>, overrun: &mut Vec<Configuration>, inspected: usize) {
        if overrun.is_empty() {
            return;
        }
        if let Some((_, rows)) = self
            .by_matcher
            .iter_mut()
            .find(|(tag, _)| Arc::ptr_eq(tag, matcher))
        {
            rows.extend(overrun.drain(..).map(|key| (key, inspected)));
        } else {
            self.by_matcher.push((
                matcher.clone(),
                overrun.drain(..).map(|key| (key, inspected)).collect(),
            ));
        }
    }
}

// Short speculative suffixes have a constant cost per token and need no
// table. This also avoids recording configurations for ordinary accepted runs.
const RECORD_AFTER_BYTES: usize = 16;

#[doc(hidden)]
pub struct LongestMatcher {
    nfa: NFA,
    #[cfg(test)]
    id: Arc<()>,
    scratch: RefCell<Scratch>,
}

struct Scratch {
    seen: Vec<usize>,
    epoch: usize,
    frontier: Vec<StateID>,
    next: Vec<StateID>,
    overrun: Vec<Configuration>,
    #[cfg(test)]
    expanded: usize,
}

impl LongestMatcher {
    fn new(patterns: &[&str]) -> Result<Self, String> {
        let nfa = NFA::new_many(patterns).map_err(|error| error.to_string())?;
        let size = nfa.states().len();
        Ok(Self {
            nfa,
            #[cfg(test)]
            id: Arc::new(()),
            scratch: RefCell::new(Scratch {
                seen: vec![0; size],
                epoch: 0,
                frontier: Vec::new(),
                next: Vec::new(),
                overrun: Vec::new(),
                #[cfg(test)]
                expanded: 0,
            }),
        })
    }

    #[cfg(test)]
    fn search(
        &self,
        source: &str,
        start: usize,
        memo: Option<&mut LexerMemo>,
    ) -> Option<(PatternID, usize)> {
        self.observe(source, start, &self.id, memo).selected
    }

    fn observe(
        &self,
        source: &str,
        start: usize,
        id: &Arc<()>,
        memo: Option<&mut LexerMemo>,
    ) -> Observation {
        let known = memo.as_deref().and_then(|memo| memo.failures(id));
        let scratch = &mut *self.scratch.borrow_mut();
        let bytes = source.as_bytes();
        scratch.frontier.clear();
        scratch.next.clear();
        scratch.overrun.clear();
        scratch.frontier.push(self.nfa.start_anchored());
        let mut best = None;
        let mut inspected = start;

        for offset in start..=bytes.len() {
            let record =
                memo.is_some() && offset - best.map_or(start, |(_, end)| end) >= RECORD_AFTER_BYTES;
            scratch.epoch = scratch.epoch.wrapping_add(1);
            if scratch.epoch == 0 {
                scratch.seen.fill(0);
                scratch.epoch = 1;
            }
            let mut endpoint: Option<PatternID> = None;
            while let Some(id) = scratch.frontier.pop() {
                let seen = &mut scratch.seen[id.as_usize()];
                if *seen == scratch.epoch {
                    continue;
                }
                *seen = scratch.epoch;
                if let Some(previous) = known.and_then(|known| known.get(&(offset, id))) {
                    inspected = inspected.max(*previous);
                    continue;
                }
                inspected = inspected.max(offset + 1);
                #[cfg(test)]
                {
                    scratch.expanded += 1;
                }
                let next_before = scratch.next.len();

                // Epsilon states stay at the same byte. Byte states advance once.
                match self.nfa.state(id) {
                    State::Match { pattern_id } => {
                        if endpoint.is_none_or(|earlier| *pattern_id < earlier) {
                            endpoint = Some(*pattern_id);
                        }
                    }
                    State::Union { alternates } => scratch.frontier.extend_from_slice(alternates),
                    State::BinaryUnion { alt1, alt2 } => scratch.frontier.extend([*alt1, *alt2]),
                    State::Capture { next, .. } => scratch.frontier.push(*next),
                    State::Look { look, next } => {
                        // Unicode boundary assertions can inspect one scalar after this position.
                        inspected = inspected.max((offset + 4).min(bytes.len() + 1));
                        if self.nfa.look_matcher().matches(*look, bytes, offset) {
                            scratch.frontier.push(*next);
                        }
                    }
                    State::ByteRange { trans } => {
                        if trans.matches(bytes, offset) {
                            scratch.next.push(trans.next);
                        }
                    }
                    State::Sparse(trans) => scratch.next.extend(trans.matches(bytes, offset)),
                    State::Dense(trans) => scratch.next.extend(trans.matches(bytes, offset)),
                    State::Fail => {}
                }
                if record && scratch.next.len() > next_before {
                    scratch.overrun.push((offset, id));
                }
            }

            if let Some(pattern) = endpoint.filter(|_| source.is_char_boundary(offset)) {
                best = Some((pattern, offset));
                scratch.overrun.clear();
            }
            if scratch.next.is_empty() {
                break;
            }
            mem::swap(&mut scratch.frontier, &mut scratch.next);
        }

        // Every surviving configuration was reached after the last accepted
        // endpoint. A match reachable from one would have extended that endpoint.
        if let Some(memo) = memo {
            memo.record(id, &mut scratch.overrun, inspected);
        }
        Observation {
            selected: best,
            inspected,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_and_thompson_choose_identical_endpoints_and_priorities() {
        let patterns = [
            "if",
            r"\p{Alphabetic}+",
            "a|ab",
            r"\d+?",
            "==",
            "=",
            r"(?m:^_+?$)",
            r"(?mR:^#)",
            r"(?-u:\ba\b)",
            r"a$",
        ];
        let dense = RuleMatcher::new(&patterns, true).unwrap();
        assert!(matches!(dense.backend, Backend::Dense(_)));
        let nfa = RuleMatcher::nfa(&patterns).unwrap();
        let mut sources = vec![String::new()];
        for _ in 0..3 {
            let additional: Vec<_> = sources
                .iter()
                .flat_map(|prefix| {
                    [
                        'i', 'f', 'a', 'b', 'β', 'é', '🐈', '=', '9', '_', '#', '\r', '\n',
                    ]
                    .map(|ch| {
                        let mut value = prefix.clone();
                        value.push(ch);
                        value
                    })
                })
                .collect();
            sources.extend(additional);
        }
        for source in sources {
            let mut dense_memo = LexerMemo::default();
            let mut nfa_memo = LexerMemo::default();
            for offset in source
                .char_indices()
                .map(|(offset, _)| offset)
                .chain([source.len()])
            {
                assert_eq!(
                    dense.search(&source, offset, &mut dense_memo).selected,
                    nfa.search(&source, offset, &mut nfa_memo).selected,
                    "source {source:?}, offset {offset}"
                );
            }
        }
        let unicode_boundary = RuleMatcher::new(&[r"\bλ\b"], true).unwrap();
        assert!(matches!(unicode_boundary.backend, Backend::Nfa(_)));
    }

    #[test]
    fn dense_adversarial_tokenization_prunes_failed_configurations() {
        let matcher = RuleMatcher::new(&["a*b", "a"], true).unwrap();
        let Backend::Dense(dense) = &matcher.backend else {
            panic!("expected DFA")
        };
        let source = "a".repeat(2048);
        let mut memo = LexerMemo::default();
        for offset in 0..source.len() {
            assert_eq!(
                matcher.search(&source, offset, &mut memo).selected,
                Some((PatternID::must(1), offset + 1))
            );
        }
        assert!(dense.work() < 40 * source.len(), "quadratic rescanning");
        assert!(memo
            .failures(&matcher.id)
            .is_some_and(|rows| rows.len() < source.len()));
    }

    #[test]
    fn longest_match_agrees_with_a_prefix_enumerator() {
        let patterns = ["if", r"\p{Alphabetic}+", "a|ab", r"\d+?", "==", "="];
        let matcher = LongestMatcher::new(&patterns).unwrap();
        let oracles: Vec<_> = patterns
            .iter()
            .map(|pattern| Regex::new(&format!(r"\A(?:{pattern})\z")).unwrap())
            .collect();
        for text in [
            "", "if", "ifé", "ifdef", "ab!", "123x", "===", "🦀", "x β", "===if",
        ] {
            for start in text
                .char_indices()
                .map(|(offset, _)| offset)
                .chain([text.len()])
            {
                let mut expected = None;
                for end in start..=text.len() {
                    if let Some(prefix) = text.get(start..end) {
                        if let Some(index) = oracles.iter().position(|regex| regex.is_match(prefix))
                        {
                            expected = Some((PatternID::must(index), end));
                        }
                    }
                }
                assert_eq!(
                    matcher.search(text, start, None),
                    expected,
                    "{text:?} at {start}"
                );
            }
        }
    }

    fn scan_all(
        matcher: &LongestMatcher,
        source: &str,
        mut memo: Option<&mut LexerMemo>,
    ) -> Vec<(PatternID, usize)> {
        let mut offset = 0;
        let mut tokens = Vec::new();
        while offset < source.len() {
            if let Some((pattern, end)) = matcher.search(source, offset, memo.as_deref_mut()) {
                tokens.push((pattern, end));
                offset = end;
            } else {
                offset += source[offset..].chars().next().unwrap().len_utf8();
            }
        }
        tokens
    }

    #[test]
    fn tabulation_preserves_tokens_and_priority_with_real_source_assertions() {
        let matcher =
            LongestMatcher::new(&[r"a*b", r"a(?:éa)*b", r"(?m:^a+$)", r"\ba\b", "a", "é", "b"])
                .unwrap();
        for text in [
            "a".repeat(130) + "éa",
            "a".repeat(120)
                + "b
" + &"a".repeat(100)
                + "!éa",
            "aé".repeat(30)
                + "a
βaé",
            "🦀 a
aaaa
"
            .repeat(8),
        ] {
            let mut memo = LexerMemo::default();
            let cached = scan_all(&matcher, &text, Some(&mut memo));
            assert_eq!(cached, scan_all(&matcher, &text, None));
            for (offset, _) in text.char_indices().rev() {
                assert_eq!(
                    matcher.search(&text, offset, Some(&mut memo)),
                    matcher.search(&text, offset, None)
                );
            }
        }
    }

    #[test]
    fn repeated_failed_extensions_have_linear_scan_work() {
        fn work(size: usize, cached: bool) -> usize {
            let matcher = LongestMatcher::new(&["a*b", "a"]).unwrap();
            let input = "a".repeat(size);
            let mut memo = LexerMemo::default();
            let tokens = scan_all(&matcher, &input, cached.then_some(&mut memo));
            assert_eq!(tokens.len(), size);
            for (index, token) in tokens.into_iter().enumerate() {
                assert_eq!(token, (PatternID::must(1), index + 1));
            }
            let evaluated = matcher.scratch.borrow().expanded;
            evaluated
        }

        assert!(work(512, false) > 16 * work(512, true));
        assert!(work(4096, true) < 3 * work(2048, true));
    }

    #[test]
    fn memoized_failures_are_private_to_each_compiled_matcher() {
        let first = RuleMatcher::new(&["a*b", "a"], true).unwrap();
        let second = RuleMatcher::new(&["a+", "b"], true).unwrap();
        let text = "a".repeat(128);
        let mut input = super::super::LexerState::new(&text);
        let start = input.cursor();
        assert_eq!(input.run_rules(&first), Some(PatternID::must(1)));
        input.advance_to_cursor(start);
        assert_eq!(input.run_rules(&second), Some(PatternID::must(0)));
        assert_eq!(input.offset(), text.len());
    }

    #[test]
    fn assertions_use_the_real_source_on_both_sides() {
        let matcher = LongestMatcher::new(&[r"\bif\b", r"\p{Alphabetic}+", r"(?m:^foo$)"]).unwrap();
        assert_eq!(
            matcher.search(" if;", 1, None),
            Some((PatternID::must(0), 3))
        );
        assert_eq!(
            matcher.search("éif;", 2, None),
            Some((PatternID::must(1), 4))
        );
        assert_eq!(
            matcher.search(" ifé;", 1, None),
            Some((PatternID::must(1), 5))
        );

        let lines = LongestMatcher::new(&[r"(?m:^foo$)", r"[a-z]+"]).unwrap();
        assert_eq!(
            lines.search("x\nfoo\nbar", 2, None),
            Some((PatternID::must(0), 5))
        );
        assert_eq!(
            lines.search("xfoo\nbar", 1, None),
            Some((PatternID::must(1), 4))
        );
    }
}
