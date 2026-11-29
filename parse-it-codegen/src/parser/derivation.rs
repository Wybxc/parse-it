//! Demand for captured values at a construction boundary.

use std::collections::VecDeque;

use super::{
    capture::References,
    core::{sequence_reads, Construction, EnvironmentSpec, Kind, Node, Rule, RuleId, Terminal},
};

pub(super) struct CaptureDemand {
    pub(super) reads: References,
    pub(super) recognition: bool,
    pub(super) output: bool,
}

pub(super) fn demands(parts: &[Node], action: Option<&Construction>) -> Vec<CaptureDemand> {
    let predicate_reads = action
        .and_then(|action| action.predicate.as_ref())
        .map(|predicate| predicate.used_names.clone())
        .unwrap_or_default();
    parts
        .iter()
        .zip(sequence_reads(parts, predicate_reads))
        .map(|(part, reads)| CaptureDemand {
            recognition: part.captures.needed_by(&reads),
            output: !part.captures.is_empty()
                && action.is_none_or(|action| {
                    action.uses_aggregate || part.captures.needed_by(&action.used_names)
                }),
            reads,
        })
        .collect()
}

pub(super) fn select(rules: &mut [Rule], environment: EnvironmentSpec) {
    let mut dependents = vec![Vec::new(); rules.len()];
    let mut eager = VecDeque::new();
    for rule in rules.iter_mut() {
        let mut calls = Vec::new();
        rule.deferred = rule.recovery.is_none()
            && rule.iterative_prefix == 0
            && supports(&rule.body, rule, environment, &mut calls);
        if rule.deferred {
            for call in calls {
                dependents[call.0].push(rule.id);
            }
        } else {
            eager.push_back(rule.id);
        }
    }

    // Only output demanded from a call needs a replayable construction plan.
    // Immediate or discarded calls can use their usual value paths.
    while let Some(id) = eager.pop_front() {
        for &caller in &dependents[id.0] {
            if std::mem::replace(&mut rules[caller.0].deferred, false) {
                eager.push_back(caller);
            }
        }
    }
}

fn supports(
    node: &Node,
    rule: &Rule,
    environment: EnvironmentSpec,
    calls: &mut Vec<RuleId>,
) -> bool {
    if node.captures.is_empty() {
        return true;
    }
    match &node.kind {
        Kind::Construct(action) => {
            if action.fallible
                || action.recognition_action
                || action.predicate.as_ref().is_some_and(|p| p.uses_aggregate)
                || (environment.context && action.used_names.contains_name("context"))
                || rule
                    .parameters
                    .iter()
                    .any(|parameter| action.used_names.contains(&parameter.name))
            {
                return false;
            }
            let Kind::Sequence(parts) = &action.body.kind else {
                unreachable!("an action is attached to a production sequence");
            };
            supports_sequence(parts, Some(action), rule, environment, calls)
        }
        Kind::Sequence(parts) => supports_sequence(parts, None, rule, environment, calls),
        Kind::Choice { branches, .. } => branches
            .iter()
            .all(|branch| supports(branch, rule, environment, calls)),
        Kind::Bind(body) | Kind::Repeat { body, .. } | Kind::WithSpan { body, .. } => {
            supports(body, rule, environment, calls)
        }
        Kind::List { item, .. } => supports(item, rule, environment, calls),
        Kind::Call(id, _) => {
            calls.push(*id);
            true
        }
        Kind::Terminal(Terminal::Character(_) | Terminal::Literal(_)) => true,
        _ => false,
    }
}

fn supports_sequence(
    parts: &[Node],
    action: Option<&Construction>,
    rule: &Rule,
    environment: EnvironmentSpec,
    calls: &mut Vec<RuleId>,
) -> bool {
    // The eager emitter already handles shadowing while executing a sequence.
    // A deferred action binds all its retained names at a single boundary.
    let mut names = crate::hash::HashSet::default();
    if parts
        .iter()
        .flat_map(|part| part.captures.names())
        .any(|name| !names.insert(name))
    {
        return false;
    }
    parts
        .iter()
        .zip(demands(parts, action))
        .all(|(part, demand)| {
            !demand.output || (!demand.recognition && supports(part, rule, environment, calls))
        })
}
