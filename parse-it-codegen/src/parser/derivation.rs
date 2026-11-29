//! Select the closed fragment whose values can be constructed after matching.

use super::core::{Kind, Node, Rule, Terminal};

pub(super) fn select(rules: &mut [Rule]) {
    let mut eligible: Vec<_> = rules
        .iter()
        .map(|rule| {
            rule.parameters.is_empty()
                && rule.recovery.is_none()
                && rule.iterative_prefix == 0
                && supports(&rule.body)
        })
        .collect();

    loop {
        let mut changed = false;
        for rule in rules.iter() {
            if !eligible[rule.id.0] {
                continue;
            }
            let mut closes = true;
            rule.body.walk(&mut |node| {
                if let Kind::Call(id, _) = node.kind {
                    closes &= eligible[id.0];
                }
            });
            if !closes {
                eligible[rule.id.0] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for rule in rules {
        rule.deferred = eligible[rule.id.0];
    }
}

fn supports(node: &Node) -> bool {
    match &node.kind {
        Kind::Choice { branches, .. } => branches.iter().all(supports),
        Kind::Construct(data) => {
            data.predicate.is_none()
                && !data.fallible
                && !data.recognition_action
                && matches!(&data.body.kind, Kind::Sequence(parts)
                    if parts.iter().all(supports_part))
        }
        _ => false,
    }
}

fn supports_part(node: &Node) -> bool {
    match &node.kind {
        Kind::Bind(body) => supports_part(body),
        Kind::Call(_, args) => args.is_empty(),
        Kind::Terminal(Terminal::Character(_) | Terminal::Literal(_))
        | Kind::Empty
        | Kind::End
        | Kind::Cut => true,
        _ => false,
    }
}
