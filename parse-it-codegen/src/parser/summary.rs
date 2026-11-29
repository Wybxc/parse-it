//! Conservative facts for resolved grammar operations.

use std::collections::VecDeque;

use proc_macro2::Span;
use syn::visit::Visit;

use crate::syntax::External;

use super::{
    capture::References,
    core::{
        literal_bound, sequence_demands, Bounds, Construction, EnvironmentSpec, Kind, Node, RuleId,
        Terminal,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Approximation {
    Impossible,
    Unknown,
    Proven,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Effects {
    pub(super) emit: EffectSet,
    pub(super) check: EffectSet,
}

impl Effects {
    const NONE: Self = Self::both(EffectSet(0));

    const fn both(effects: EffectSet) -> Self {
        Self {
            emit: effects,
            check: effects,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            emit: self.emit.union(other.emit),
            check: self.check.union(other.check),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct EffectSet(u8);

impl EffectSet {
    const RUST: Self = Self(1 << 0);
    const CONTEXT: Self = Self(1 << 1);
    const CONSTRUCTION_STATE: Self = Self(1 << 2);
    const RECOGNITION_STATE: Self = Self(1 << 3);
    const USER_FAILURE: Self = Self(1 << 4);
    const DEPENDENCY: Self = Self(1 << 5);
    const CUT: Self = Self(1 << 6);
    const REPAIR: Self = Self(1 << 7);

    const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) fn strict_memoizable(self) -> bool {
        // Strict mode never applies repairs. Cut is local to rule choices.
        // A dependent argument without a Rust effect is a literal constant.
        let replayable = Self::REPAIR.union(Self::CUT).union(Self::DEPENDENCY);
        self.0 & !replayable.0 == 0
    }

    fn expression(expr: &syn::Expr, environment: EnvironmentSpec) -> Self {
        if trivial(expr) {
            return Self(0);
        }
        let mut refs = References::default();
        refs.visit_expr(expr);
        let mut effects = Self::RUST;
        for (active, name, effect) in [
            (environment.context, "context", Self::CONTEXT),
            (environment.state, "state", Self::CONSTRUCTION_STATE),
            (
                environment.recognition,
                "recognition",
                Self::RECOGNITION_STATE,
            ),
        ] {
            if active && refs.contains_name(name) {
                effects = effects.union(effect);
            }
        }
        effects
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Possibilities {
    productive: bool,
    nullable: bool,
    // An upper bound on successful consumption, independent of nullability.
    progress: bool,
    effects: Effects,
}

impl Possibilities {
    const EMPTY: Self = Self {
        productive: true,
        nullable: true,
        progress: false,
        effects: Effects::NONE,
    };
    const TOKEN: Self = Self {
        nullable: false,
        progress: true,
        ..Self::EMPTY
    };

    fn sequence(self, other: Self) -> Self {
        Self {
            productive: self.productive && other.productive,
            nullable: self.nullable && other.nullable,
            progress: self.progress || other.progress,
            effects: self.effects.union(other.effects),
        }
    }

    fn choice(self, other: Self) -> Self {
        Self {
            productive: self.productive || other.productive,
            nullable: self.nullable || other.nullable,
            progress: self.progress || other.progress,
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

pub(super) struct LeftCall {
    pub(super) target: RuleId,
    pub(super) span: Span,
    pub(super) in_lookahead: bool,
}

pub(super) struct Analysis<'a> {
    rules: &'a [Node],
    externals: &'a [External],
    environment: EnvironmentSpec,
    facts: Vec<Possibilities>,
    eof: Vec<Option<AtEnd>>,
    call_counts: Vec<usize>,
}

impl<'a> Analysis<'a> {
    pub(super) fn new(
        rules: &'a [Node],
        externals: &'a [External],
        environment: EnvironmentSpec,
        recovery_points: &[bool],
    ) -> Self {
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
            environment,
            facts: vec![Possibilities::default(); rules.len()],
            eof: vec![None; rules.len()],
            call_counts,
        };
        let mut pending: VecDeque<_> = (0..rules.len()).collect();
        let mut queued = vec![true; rules.len()];
        while let Some(index) = pending.pop_front() {
            queued[index] = false;
            let mut facts = analysis.possibilities(&rules[index]);
            if recovery_points[index] {
                facts.effects = facts.effects.union(Effects::both(EffectSet::REPAIR));
            }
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

    pub(super) fn rules(&self) -> &'a [Node] {
        self.rules
    }

    pub(super) fn left_calls(&self, node: &Node) -> Vec<LeftCall> {
        let mut calls = Vec::new();
        self.collect_left_calls(node, false, &mut calls);
        calls
    }

    fn collect_left_calls(&self, node: &Node, in_lookahead: bool, calls: &mut Vec<LeftCall>) {
        match &node.kind {
            Kind::Call(target, _) => calls.push(LeftCall {
                target: *target,
                span: node.span,
                in_lookahead,
            }),
            Kind::Sequence(parts) => {
                for part in parts {
                    self.collect_left_calls(part, in_lookahead, calls);
                    let nullable = match part.kind {
                        Kind::Call(id, _) => self.nullable(id) != Approximation::Impossible,
                        _ => self.possibilities(part).nullable,
                    };
                    if !nullable {
                        break;
                    }
                }
            }
            Kind::Choice { branches, .. } => {
                for (index, branch) in branches.iter().enumerate() {
                    if !self.shadowed(&branches[..index], branch) {
                        self.collect_left_calls(branch, in_lookahead, calls);
                    }
                }
            }
            Kind::Repeat { body, bounds } if bounds.maximum() != Some(0) => {
                self.collect_left_calls(body, in_lookahead, calls);
            }
            Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body)
            | Kind::WithSpan { body, .. }
            | Kind::List { item: body, .. } => {
                self.collect_left_calls(body, in_lookahead, calls);
            }
            Kind::Lookahead { body, .. } => self.collect_left_calls(body, true, calls),
            Kind::Construct(action) => self.collect_left_calls(&action.body, in_lookahead, calls),
            _ => {}
        }
    }

    pub(super) fn shadowed(&self, previous: &[Node], branch: &Node) -> bool {
        previous.iter().any(|earlier| {
            let operand = match &earlier.kind {
                Kind::Construct(action) if action.predicate.is_some() || action.fallible => {
                    return false
                }
                Kind::Construct(action) => &action.body,
                _ => earlier,
            };
            if !failure_modes(operand).mismatch {
                return true;
            }
            let later = match &branch.kind {
                Kind::Construct(action) => &action.body,
                _ => branch,
            };
            if self.possibilities(operand).effects.emit.0 != 0 {
                return false;
            }
            let (Kind::Sequence(before), Kind::Sequence(after)) = (&operand.kind, &later.kind)
            else {
                return false;
            };
            before.len() <= after.len() && before.iter().zip(after).all(|(a, b)| same_match(a, b))
        })
    }

    pub(super) fn check_repetitions(&self) -> Result<(), (RuleId, syn::Error)> {
        for (index, rule) in self.rules.iter().enumerate() {
            let mut invalid = None;
            rule.walk(&mut |node| {
                if invalid.is_some() {
                    return;
                }
                let operand = match &node.kind {
                    Kind::Repeat {
                        body,
                        bounds: Bounds::Unbounded(_),
                    } => {
                        let message = if !failure_modes(body).mismatch {
                            Some("a repeated expression must be able to fail")
                        } else if !self.possibilities(body).progress {
                            Some("a repeated expression must be able to consume input")
                        } else { None };
                        if let Some(message) = message {
                            invalid = Some((body.span, message));
                            return;
                        }
                        body
                    }
                    Kind::List { item, .. } => item,
                    _ => return,
                };
                if at_end(operand, &mut |id| self.eof[id.0].unwrap()) == AtEnd::Matches
                {
                    invalid = Some((operand.span,
                        "an unbounded repetition operand can succeed without consuming tokens at end of input"));
                }
            });
            if let Some((span, message)) = invalid {
                let error = syn::Error::new(span, message);
                return Err((RuleId(index), error));
            }
        }
        Ok(())
    }

    fn sequence_possibilities(
        &self,
        parts: &[Node],
        action: Option<&Construction>,
    ) -> Possibilities {
        let mut demands = None;
        let mut result = Possibilities::EMPTY;
        for (index, part) in parts.iter().enumerate() {
            let mut facts = self.possibilities(part);
            if !part.captures.is_empty() && facts.effects.emit != facts.effects.check {
                let demands = demands.get_or_insert_with(|| sequence_demands(parts, action));
                if demands[index].recognition {
                    facts.effects.check = facts.effects.check.union(facts.effects.emit);
                }
            }
            result = result.sequence(facts);
        }
        result
    }

    fn possibilities(&self, node: &Node) -> Possibilities {
        match &node.kind {
            Kind::Empty | Kind::End => Possibilities::EMPTY,
            Kind::Cut => Possibilities {
                effects: Effects::both(EffectSet::CUT),
                ..Possibilities::EMPTY
            },
            Kind::Terminal(Terminal::Typed(_)) => Possibilities {
                effects: Effects::both(EffectSet::RUST),
                ..Possibilities::TOKEN
            },
            Kind::Terminal(_) => Possibilities::TOKEN,
            Kind::Expect { .. } => Possibilities {
                effects: Effects::both(EffectSet::REPAIR),
                ..Possibilities::TOKEN
            },
            Kind::External(id) => Possibilities {
                effects: Effects::both(EffectSet::RUST),
                nullable: !self.externals[id.0].consumes,
                ..Possibilities::TOKEN
            },
            Kind::Call(id, arguments) => {
                let mut facts = self.facts[id.0];
                if !arguments.is_empty() {
                    let effects = arguments
                        .iter()
                        .fold(EffectSet::DEPENDENCY, |effects, expr| {
                            effects.union(EffectSet::expression(expr, self.environment))
                        });
                    facts.effects = facts.effects.union(Effects::both(effects));
                }
                facts
            }
            Kind::Sequence(parts) => self.sequence_possibilities(parts, None),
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
                        progress: body.progress,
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
                            let mut effects = EffectSet::DEPENDENCY
                                .union(EffectSet::expression(min, self.environment));
                            if let Some(max) = max {
                                effects =
                                    effects.union(EffectSet::expression(max, self.environment));
                            }
                            // A dynamic bound is still evaluated as Rust code.
                            body.effects
                                .union(Effects::both(effects.union(EffectSet::RUST)))
                        } else {
                            body.effects
                        };
                        if literal.unwrap_or(0) == 0 {
                            Possibilities {
                                effects,
                                progress: body.progress && bounds.maximum() != Some(0),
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
                    progress: item.progress,
                    effects: item.effects.union(self.possibilities(separator).effects),
                }
            }
            Kind::Lookahead { body, positive } => {
                let body = self.possibilities(body);
                let productive = !positive || body.productive;
                Possibilities {
                    productive,
                    nullable: productive,
                    progress: false,
                    effects: body.effects,
                }
            }
            Kind::WithSpan { body, .. }
            | Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body) => self.possibilities(body),
            Kind::Construct(action) => {
                let Kind::Sequence(parts) = &action.body.kind else {
                    unreachable!("an action is attached to a production sequence");
                };
                let mut body = self.sequence_possibilities(parts, Some(action));
                let mut construction = EffectSet::expression(&action.action, self.environment);
                if action.fallible {
                    construction = construction.union(EffectSet::USER_FAILURE);
                }
                let predicate = action.predicate.as_ref().map_or(EffectSet(0), |predicate| {
                    EffectSet::expression(&predicate.expression, self.environment)
                        .union(EffectSet::USER_FAILURE)
                });
                body.effects = body.effects.union(Effects {
                    emit: predicate.union(construction),
                    check: if action.fallible || action.recognition_action {
                        predicate.union(construction)
                    } else {
                        predicate
                    },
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

#[derive(Clone, Copy, Default)]
struct Failures {
    mismatch: bool,
    committed: bool,
    fatal: bool,
    cuts: bool,
}

impl Failures {
    fn union(self, other: Self) -> Self {
        Self {
            mismatch: self.mismatch || other.mismatch,
            committed: self.committed || other.committed,
            fatal: self.fatal || other.fatal,
            cuts: self.cuts || other.cuts,
        }
    }
}

// Upper bounds on failure before any enclosing choice handles it. For a call
// the seed, user effects and resource state may be opaque. No proof of
// fallthrough or guaranteed success relies on inspecting an inactive seed.
fn failure_modes(node: &Node) -> Failures {
    match &node.kind {
        Kind::Empty => Failures::default(),
        Kind::Cut => Failures {
            cuts: true,
            ..Failures::default()
        },
        Kind::Terminal(_) | Kind::End | Kind::Expect { .. } => Failures {
            mismatch: true,
            fatal: true,
            ..Failures::default()
        },
        Kind::Call(..) | Kind::External(_) => Failures {
            mismatch: true,
            fatal: true,
            committed: true,
            ..Failures::default()
        },
        Kind::Sequence(parts) => {
            let mut failures = parts
                .iter()
                .map(failure_modes)
                .fold(Failures::default(), Failures::union);
            failures.committed |= failures.mismatch && failures.cuts;
            failures
        }
        Kind::Choice { branches, .. } => branches.iter().map(failure_modes).fold(
            Failures {
                mismatch: true,
                ..Failures::default()
            },
            |before, after| Failures {
                mismatch: before.mismatch && after.mismatch,
                cuts: false,
                ..before.union(after)
            },
        ),
        Kind::Repeat { body, bounds } => {
            let body = failure_modes(body);
            Failures {
                mismatch: bounds.minimum() != Some(0) && body.mismatch,
                fatal: true,
                ..body
            }
        }
        Kind::Lookahead { body, positive } => Failures {
            mismatch: true,
            fatal: !*positive || failure_modes(body).fatal,
            ..Failures::default()
        },
        Kind::List {
            item,
            separator,
            required,
            ..
        } => {
            let item = failure_modes(item);
            let separator = failure_modes(separator);
            Failures {
                mismatch: *required && item.mismatch,
                fatal: true,
                ..item.union(separator)
            }
        }
        Kind::Argument { body, .. }
        | Kind::Erase(body)
        | Kind::Bind(body)
        | Kind::WithSpan { body, .. } => failure_modes(body),
        Kind::Construct(action) => {
            let body = failure_modes(&action.body);
            Failures {
                mismatch: body.mismatch || action.predicate.is_some(),
                committed: body.committed || (body.cuts && action.predicate.is_some()),
                fatal: body.fatal || action.fallible,
                ..body
            }
        }
    }
}

fn same_match(left: &Node, right: &Node) -> bool {
    fn all_match(a: &[Node], b: &[Node]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_match(a, b))
    }

    match (&left.kind, &right.kind) {
        (
            Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body)
            | Kind::WithSpan { body, .. },
            _,
        ) => same_match(body, right),
        (
            _,
            Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body)
            | Kind::WithSpan { body, .. },
        ) => same_match(left, body),
        (Kind::Empty, Kind::Empty) | (Kind::End, Kind::End) => true,
        (Kind::Terminal(Terminal::Character(a)), Kind::Terminal(Terminal::Character(b))) => {
            a.value() == b.value()
        }
        (Kind::Terminal(Terminal::Literal(a)), Kind::Terminal(Terminal::Literal(b))) => {
            a.value() == b.value()
        }
        (Kind::Terminal(Terminal::Character(ch)), Kind::Terminal(Terminal::Literal(text)))
        | (Kind::Terminal(Terminal::Literal(text)), Kind::Terminal(Terminal::Character(ch))) => {
            let text = text.value();
            text.len() == ch.value().len_utf8() && text.starts_with(ch.value())
        }
        (Kind::Terminal(Terminal::Pattern(a, _)), Kind::Terminal(Terminal::Pattern(b, _))) => {
            a == b
        }
        (Kind::Call(a, a_args), Kind::Call(b, b_args)) => a == b && a_args == b_args,
        (Kind::Sequence(a), Kind::Sequence(b))
        | (Kind::Choice { branches: a, .. }, Kind::Choice { branches: b, .. }) => all_match(a, b),
        (
            Kind::Repeat {
                body: a,
                bounds: a_bound,
            },
            Kind::Repeat {
                body: b,
                bounds: b_bound,
            },
        ) => a_bound == b_bound && same_match(a, b),
        (
            Kind::Lookahead {
                body: a,
                positive: a_kind,
            },
            Kind::Lookahead {
                body: b,
                positive: b_kind,
            },
        ) => a_kind == b_kind && same_match(a, b),
        (
            Kind::List {
                item: a,
                separator: a_sep,
                required: ar,
                trailing: at,
            },
            Kind::List {
                item: b,
                separator: b_sep,
                required: br,
                trailing: bt,
            },
        ) => ar == br && at == bt && same_match(a, b) && same_match(a_sep, b_sep),
        _ => false,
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
        Kind::Argument { body, .. }
        | Kind::Erase(body)
        | Kind::Bind(body)
        | Kind::WithSpan { body, .. } => at_end(body, callee),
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
        Kind::Argument { body, .. }
        | Kind::Erase(body)
        | Kind::Bind(body)
        | Kind::WithSpan { body, .. } => literal_head(body),
        Kind::Construct(action) => literal_head(&action.body),
        _ => None,
    }
}
