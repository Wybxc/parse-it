use std::{cell::RefCell, mem};

use regex_automata::{
    nfa::thompson::{State, NFA},
    util::primitives::StateID,
    Anchored, Input, PatternID,
};

use super::Regex;

/// Compiled rules used by generated lexers.
#[doc(hidden)]
pub enum RuleMatcher {
    Ordered(Regex),
    Longest(LongestMatcher),
}

impl RuleMatcher {
    pub fn new(patterns: &[&str], longest: bool) -> Result<Self, String> {
        if longest {
            LongestMatcher::new(patterns).map(Self::Longest)
        } else {
            Regex::new_many(patterns)
                .map(Self::Ordered)
                .map_err(|error| error.to_string())
        }
    }

    pub(super) fn search(&self, source: &str, from: usize) -> Option<(PatternID, usize)> {
        match self {
            Self::Ordered(regex) => {
                let input = Input::new(source).range(from..).anchored(Anchored::Yes);
                regex.search_half(&input).map(|m| (m.pattern(), m.offset()))
            }
            Self::Longest(matcher) => matcher.search(source, from),
        }
    }
}

#[doc(hidden)]
pub struct LongestMatcher {
    nfa: NFA,
    scratch: RefCell<Scratch>,
}

struct Scratch {
    seen: Vec<usize>,
    epoch: usize,
    frontier: Vec<StateID>,
    next: Vec<StateID>,
}

impl LongestMatcher {
    fn new(patterns: &[&str]) -> Result<Self, String> {
        let nfa = NFA::new_many(patterns).map_err(|error| error.to_string())?;
        let size = nfa.states().len();
        Ok(Self {
            nfa,
            scratch: RefCell::new(Scratch {
                seen: vec![0; size],
                epoch: 0,
                frontier: Vec::new(),
                next: Vec::new(),
            }),
        })
    }

    fn search(&self, source: &str, start: usize) -> Option<(PatternID, usize)> {
        let scratch = &mut *self.scratch.borrow_mut();
        let bytes = source.as_bytes();
        scratch.frontier.clear();
        scratch.next.clear();
        scratch.frontier.push(self.nfa.start_anchored());
        let mut best = None;

        for offset in start..=bytes.len() {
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
            }

            if let Some(pattern) = endpoint.filter(|_| source.is_char_boundary(offset)) {
                best = Some((pattern, offset));
            }
            if scratch.next.is_empty() {
                break;
            }
            mem::swap(&mut scratch.frontier, &mut scratch.next);
        }

        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                assert_eq!(matcher.search(text, start), expected, "{text:?} at {start}");
            }
        }
    }

    #[test]
    fn assertions_use_the_real_source_on_both_sides() {
        let matcher = LongestMatcher::new(&[r"\bif\b", r"\p{Alphabetic}+", r"(?m:^foo$)"]).unwrap();
        assert_eq!(matcher.search(" if;", 1), Some((PatternID::must(0), 3)));
        assert_eq!(matcher.search("éif;", 2), Some((PatternID::must(1), 4)));
        assert_eq!(matcher.search(" ifé;", 1), Some((PatternID::must(1), 5)));

        let lines = LongestMatcher::new(&[r"(?m:^foo$)", r"[a-z]+"]).unwrap();
        assert_eq!(
            lines.search("x\nfoo\nbar", 2),
            Some((PatternID::must(0), 5))
        );
        assert_eq!(lines.search("xfoo\nbar", 1), Some((PatternID::must(1), 4)));
    }
}
