//! Conservative facts for resolved grammar operations.

use std::collections::VecDeque;

use crate::syntax::External;

use super::{
    core::{Bounds, Kind, Node, RuleId, Terminal},
    frontend::literal_bound,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Approximation {
    Impossible,
    Unknown,
    Proven,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Effects {
    pub(super) opaque_emit: bool,
    pub(super) opaque_check: bool,
}

impl Effects {
    const OPAQUE: Self = Self {
        opaque_emit: true,
        opaque_check: true,
    };

    fn union(self, other: Self) -> Self {
        Self {
            opaque_emit: self.opaque_emit || other.opaque_emit,
            opaque_check: self.opaque_check || other.opaque_check,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Possibilities {
    productive: bool,
    nullable: bool,
    effects: Effects,
}

impl Possibilities {
    const EMPTY: Self = Self {
        productive: true,
        nullable: true,
        effects: Effects {
            opaque_emit: false,
            opaque_check: false,
        },
    };
    const TOKEN: Self = Self {
        nullable: false,
        ..Self::EMPTY
    };

    fn sequence(self, other: Self) -> Self {
        Self {
            productive: self.productive && other.productive,
            nullable: self.nullable && other.nullable,
            effects: self.effects.union(other.effects),
        }
    }

    fn choice(self, other: Self) -> Self {
        Self {
            productive: self.productive || other.productive,
            nullable: self.nullable || other.nullable,
            effects: self.effects.union(other.effects),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AtEnd {
    Matches,
    Mismatch,
    Unknown,
}

pub(super) struct Analysis<'a> {
    rules: &'a [Node],
    externals: &'a [External],
    facts: Vec<Possibilities>,
    eof: Vec<Option<AtEnd>>,
    call_counts: Vec<usize>,
}

impl<'a> Analysis<'a> {
    pub(super) fn new(rules: &'a [Node], externals: &'a [External]) -> Self {
        let mut dependents = vec![Vec::new(); rules.len()];
        let mut call_counts = vec![0; rules.len()];
        for (index, rule) in rules.iter().enumerate() {
            rule.walk(&mut |node| {
                if let Kind::Call(id, _) = node.kind {
                    call_counts[id.0] += 1;
                    if dependents[id.0].last() != Some(&index) {
                        dependents[id.0].push(index);
                    }
                }
            });
        }
        let mut analysis = Self {
            rules,
            externals,
            facts: vec![Possibilities::default(); rules.len()],
            eof: vec![None; rules.len()],
            call_counts,
        };
        let mut pending: VecDeque<_> = (0..rules.len()).collect();
        let mut queued = vec![true; rules.len()];
        while let Some(index) = pending.pop_front() {
            queued[index] = false;
            let facts = analysis.possibilities(&rules[index]);
            if analysis.facts[index] == facts {
                continue;
            }
            analysis.facts[index] = facts;
            for &dependent in &dependents[index] {
                if !std::mem::replace(&mut queued[dependent], true) {
                    pending.push_back(dependent);
                }
            }
        }
        for index in 0..rules.len() {
            analysis.rule_at_end(RuleId(index));
        }
        analysis
    }

    pub(super) fn productive(&self, id: RuleId) -> Approximation {
        if self.eof[id.0] == Some(AtEnd::Matches) {
            Approximation::Proven
        } else if self.facts[id.0].productive {
            Approximation::Unknown
        } else {
            Approximation::Impossible
        }
    }

    pub(super) fn nullable(&self, id: RuleId) -> Approximation {
        if self.eof[id.0] == Some(AtEnd::Matches) {
            Approximation::Proven
        } else if self.facts[id.0].nullable {
            Approximation::Unknown
        } else {
            Approximation::Impossible
        }
    }

    pub(super) fn effects(&self, id: RuleId) -> Effects {
        self.facts[id.0].effects
    }

    pub(super) fn call_count(&self, id: RuleId) -> usize {
        self.call_counts[id.0]
    }

    pub(super) fn check_repetitions(&self) -> Result<(), (RuleId, syn::Error)> {
        for (index, rule) in self.rules.iter().enumerate() {
            let mut invalid = None;
            rule.walk(&mut |node| {
                let operand = match &node.kind {
                    Kind::Repeat {
                        body,
                        bounds: Bounds::Unbounded(_),
                    } => body,
                    Kind::List { item, .. } => item,
                    _ => return,
                };
                if invalid.is_none()
                    && at_end(operand, &mut |id| self.eof[id.0].unwrap()) == AtEnd::Matches
                {
                    invalid = Some(operand.span);
                }
            });
            if let Some(span) = invalid {
                let error = syn::Error::new(span,
                    "an unbounded repetition operand can succeed without consuming tokens at end of input");
                return Err((RuleId(index), error));
            }
        }
        Ok(())
    }

    fn possibilities(&self, node: &Node) -> Possibilities {
        match &node.kind {
            Kind::Empty | Kind::End | Kind::Cut => Possibilities::EMPTY,
            Kind::Terminal(Terminal::Typed(_)) => Possibilities {
                effects: Effects::OPAQUE,
                ..Possibilities::TOKEN
            },
            Kind::Terminal(_) | Kind::Expect { .. } => Possibilities::TOKEN,
            Kind::External(id) => Possibilities {
                effects: Effects::OPAQUE,
                nullable: !self.externals[id.0].consumes,
                ..Possibilities::TOKEN
            },
            Kind::Call(id, arguments) => {
                let mut facts = self.facts[id.0];
                if !arguments.is_empty() {
                    facts.effects = Effects::OPAQUE;
                }
                facts
            }
            Kind::Sequence(parts) => parts.iter().fold(Possibilities::EMPTY, |facts, part| {
                facts.sequence(self.possibilities(part))
            }),
            Kind::Choice { branches, .. } => branches
                .iter()
                .fold(Possibilities::default(), |facts, part| {
                    facts.choice(self.possibilities(part))
                }),
            Kind::Repeat { body, bounds } => {
                let body = self.possibilities(body);
                match bounds {
                    Bounds::Optional | Bounds::Unbounded(0) => Possibilities {
                        effects: body.effects,
                        ..Possibilities::EMPTY
                    },
                    Bounds::Unbounded(_) => Possibilities {
                        nullable: false,
                        ..body
                    },
                    Bounds::Bounded { min, max } => {
                        let literal = literal_bound(min);
                        let opaque = literal.is_none()
                            || max.as_ref().is_some_and(|max| literal_bound(max).is_none());
                        let effects = if opaque {
                            Effects::OPAQUE
                        } else {
                            body.effects
                        };
                        if literal.unwrap_or(0) == 0 {
                            Possibilities {
                                effects,
                                ..Possibilities::EMPTY
                            }
                        } else {
                            Possibilities { effects, ..body }
                        }
                    }
                }
            }
            Kind::List {
                item,
                separator,
                required,
                ..
            } => {
                let item = self.possibilities(item);
                Possibilities {
                    productive: !required || item.productive,
                    nullable: !required,
                    effects: item.effects.union(self.possibilities(separator).effects),
                }
            }
            Kind::Lookahead { body, positive } => {
                let body = self.possibilities(body);
                let productive = !positive || body.productive;
                Possibilities {
                    productive,
                    nullable: productive,
                    effects: body.effects,
                }
            }
            Kind::WithSpan { body, .. } | Kind::Bind(body) => self.possibilities(body),
            Kind::Construct(action) => {
                let mut body = self.possibilities(&action.body);
                body.effects = body.effects.union(Effects {
                    opaque_emit: action.predicate.is_some()
                        || action.fallible
                        || !trivial(&action.action),
                    opaque_check: action.predicate.is_some() || action.fallible,
                });
                body
            }
        }
    }

    fn rule_at_end(&mut self, id: RuleId) -> AtEnd {
        if let Some(result) = self.eof[id.0] {
            return result;
        }
        // A recursive seed may grow later. A proof cannot rely on its current absence.
        self.eof[id.0] = Some(AtEnd::Unknown);
        let result = at_end(&self.rules[id.0], &mut |callee| self.rule_at_end(callee));
        self.eof[id.0] = Some(result);
        result
    }
}

fn trivial(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Lit(_) => true,
        syn::Expr::Tuple(tuple) => tuple.elems.is_empty(),
        syn::Expr::Paren(expr) => trivial(&expr.expr),
        _ => false,
    }
}

fn at_end(node: &Node, callee: &mut impl FnMut(RuleId) -> AtEnd) -> AtEnd {
    use AtEnd::{Matches, Mismatch, Unknown};

    match &node.kind {
        Kind::Empty | Kind::End => Matches,
        Kind::Terminal(_) | Kind::Expect { .. } => Mismatch,
        Kind::Cut | Kind::External(_) => Unknown,
        Kind::Call(id, args) if args.is_empty() => callee(*id),
        Kind::Call(..) => Unknown,
        Kind::Sequence(parts) => parts
            .iter()
            .map(|part| at_end(part, callee))
            .find(|result| *result != Matches)
            .unwrap_or(Matches),
        Kind::Choice { branches, .. } => branches
            .iter()
            .map(|part| at_end(part, callee))
            .find(|result| *result != Mismatch)
            .unwrap_or(Mismatch),
        Kind::Bind(body) | Kind::WithSpan { body, .. } => at_end(body, callee),
        Kind::Lookahead { body, positive } => match (at_end(body, callee), positive) {
            (Matches, false) => Mismatch,
            (Mismatch, false) => Matches,
            (result, _) => result,
        },
        Kind::Repeat { body, bounds } => {
            let body = at_end(body, callee);
            match bounds {
                Bounds::Optional if body != Unknown => Matches,
                Bounds::Unbounded(0) if body == Mismatch => Matches,
                Bounds::Unbounded(_) if body == Mismatch => Mismatch,
                Bounds::Bounded { min, max } => {
                    match (literal_bound(min), max.as_deref().map(literal_bound)) {
                        (Some(0), Some(Some(0)) | None) => Matches,
                        (Some(0), Some(Some(_))) if body != Unknown => Matches,
                        (Some(min), Some(Some(max))) if min <= max => body,
                        (Some(_), None) => body,
                        _ => Unknown,
                    }
                }
                _ => Unknown,
            }
        }
        Kind::List { item, required, .. } => match (at_end(item, callee), required) {
            (Mismatch, false) => Matches,
            (Mismatch, true) => Mismatch,
            _ => Unknown,
        },
        Kind::Construct(action) => match at_end(&action.body, callee) {
            Matches
                if action.predicate.is_some() || action.fallible || !trivial(&action.action) =>
            {
                Unknown
            }
            result => result,
        },
    }
}

pub(super) fn disjoint_literal_heads(branches: &[Node]) -> Option<Vec<&Terminal>> {
    let mut keys = crate::hash::HashSet::default();
    branches
        .iter()
        .map(|branch| {
            let term = literal_head(branch)?;
            let key = match term {
                Terminal::Character(ch) => ch.value().to_string(),
                Terminal::Literal(literal) => literal.value(),
                _ => unreachable!("only literal heads are returned"),
            };
            (!key.is_empty() && keys.insert(key)).then_some(term)
        })
        .collect()
}

fn literal_head(node: &Node) -> Option<&Terminal> {
    match &node.kind {
        Kind::Terminal(term @ (Terminal::Character(_) | Terminal::Literal(_))) => Some(term),
        Kind::Sequence(parts) => literal_head(parts.first()?),
        Kind::Bind(body) | Kind::WithSpan { body, .. } => literal_head(body),
        Kind::Construct(action) => literal_head(&action.body),
        _ => None,
    }
}
