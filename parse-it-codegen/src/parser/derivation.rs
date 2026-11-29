//! Demand for captured values at a construction boundary.

use std::collections::VecDeque;

use super::core::{
    sequence_demands, Construction, EnvironmentSpec, Kind, Node, Rule, RuleId, Terminal,
};

pub(super) fn select(rules: &mut [Rule], environment: EnvironmentSpec, recursive_only: bool) {
    let mut dependents = vec![Vec::new(); rules.len()];
    let mut dependencies = Vec::with_capacity(rules.len());
    let mut unavailable = VecDeque::new();
    for rule in rules.iter_mut() {
        let mut calls = Vec::new();
        rule.deferred = rule.recovery.is_none()
            && rule.iterative_prefix == 0
            && supports(&rule.body, rule, environment, &mut calls);
        if rule.deferred {
            for &call in &calls {
                dependents[call.0].push(rule.id);
            }
        } else {
            unavailable.push_back(rule.id);
        }
        dependencies.push(calls);
    }

    // Each output-demanded call must have a legal plan. Recognition-only
    // calls and discarded results use the ordinary value or check path.
    while let Some(id) = unavailable.pop_front() {
        for &caller in &dependents[id.0] {
            if std::mem::replace(&mut rules[caller.0].deferred, false) {
                unavailable.push_back(caller);
            }
        }
    }

    // Cost selection happens only after the legality fixed point. In auto
    // mode keep deterministic work direct unless a selected seed uses it.
    if recursive_only {
        let mut wanted = vec![false; rules.len()];
        let mut pending: Vec<_> = rules
            .iter()
            .filter(|rule| {
                rule.deferred && rule.recursion_group.is_some() && !cheap_to_clone(&rule.output)
            })
            .map(|rule| rule.id)
            .collect();
        while let Some(id) = pending.pop() {
            if !std::mem::replace(&mut wanted[id.0], true) {
                pending.extend(dependencies[id.0].iter().copied());
            }
        }
        for rule in rules {
            rule.deferred = wanted[rule.id.0];
        }
    }
}

fn cheap_to_clone(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(reference) => reference.mutability.is_none(),
        syn::Type::Tuple(tuple) => tuple.elems.iter().all(cheap_to_clone),
        syn::Type::Path(path) if path.qself.is_none() => {
            path.path.get_ident().is_some_and(|name| {
                matches!(
                    name.to_string().as_str(),
                    "bool"
                        | "char"
                        | "usize"
                        | "isize"
                        | "u8"
                        | "u16"
                        | "u32"
                        | "u64"
                        | "u128"
                        | "i8"
                        | "i16"
                        | "i32"
                        | "i64"
                        | "i128"
                        | "f32"
                        | "f64"
                )
            })
        }
        _ => false,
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
        Kind::Bind(body)
        | Kind::Argument { body, .. }
        | Kind::Repeat { body, .. }
        | Kind::WithSpan { body, .. } => supports(body, rule, environment, calls),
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
    parts
        .iter()
        .zip(sequence_demands(parts, action))
        .all(|(part, demand)| {
            !demand.output || (!demand.recognition && supports(part, rule, environment, calls))
        })
}
