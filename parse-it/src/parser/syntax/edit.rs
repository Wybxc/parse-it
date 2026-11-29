use std::{fmt, iter, sync::Arc};

use rustc_hash::FxHashMap;

use crate::Span;

use super::{
    relative, Anchor, GreenNode, NodeChildren, SyntaxElement, SyntaxToken, SyntaxTokenKind,
    SyntaxTree, TokenIndex,
};

/// Identity of a nonempty, matched source token in a syntax tree.
///
/// An edit can preserve this identity even when the token's byte span and event
/// index move. Use the token in the current tree to find its current position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyntaxTokenId {
    session: usize,
    index: TokenIndex,
}

#[derive(Debug, Clone, Default)]
pub(super) struct TokenOrigins(Vec<TokenRun>);

#[derive(Debug, Clone)]
struct TokenRun {
    start: TokenIndex,
    end: TokenIndex,
    origin: SyntaxTokenId,
}

impl TokenOrigins {
    fn get(&self, index: TokenIndex) -> Option<SyntaxTokenId> {
        let preceding = self.0.partition_point(|run| run.start <= index);
        let run = self.0.get(preceding.checked_sub(1)?)?;
        (index < run.end).then(|| SyntaxTokenId {
            session: run.origin.session,
            index: TokenIndex(run.origin.index.0 + (index.0 - run.start.0)),
        })
    }

    fn push(&mut self, index: TokenIndex, origin: SyntaxTokenId) {
        if let Some(previous) = self.0.last_mut() {
            if previous.end == index
                && previous.origin.session == origin.session
                && previous.origin.index.0 + (index.0 - previous.start.0) == origin.index.0
            {
                previous.end.0 += 1;
                return;
            }
        }
        self.0.push(TokenRun {
            start: index,
            end: TokenIndex(index.0 + 1),
            origin,
        });
    }
}

/// An invalid source edit or a parse of a different source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxEditError {
    /// The edit splits a UTF-8 character or does not describe the source change.
    InvalidEdit,
    /// The supplied parser returned a tree whose source differs from the new input.
    SourceMismatch,
}

impl fmt::Display for SyntaxEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEdit => "edit does not describe one UTF-8 source replacement",
            Self::SourceMismatch => "syntax parser returned a tree for different source text",
        })
    }
}

impl std::error::Error for SyntaxEditError {}

impl SyntaxTree<'_> {
    /// Identify a nonempty matched leaf belonging to this tree.
    pub fn token_id(&self, token: &SyntaxToken) -> Option<SyntaxTokenId> {
        let (index, _) = matched(token)?;
        Some(self.id_at(index))
    }

    fn id_at(&self, index: TokenIndex) -> SyntaxTokenId {
        self.token_origins.get(index).unwrap_or(SyntaxTokenId {
            session: self.session,
            index,
        })
    }

    /// Reparse one source replacement and share unchanged syntax with this tree.
    ///
    /// `replaced` uses byte offsets in the old source. The length of the new
    /// text within the edit follows from the two source lengths. Pass the
    /// same syntax entrypoint and settings as for the original parse.
    ///
    /// A full syntax pass supplies the new structure and diagnostics. Matched
    /// leaves with unchanged text and boundaries retain their token identities
    /// on either side of the edit. Subtrees with unchanged absolute layout and
    /// inspected event ranges in the untouched prefix can share green nodes.
    pub fn reparse_with<'next>(
        &self,
        source: &'next str,
        replaced: Span,
        parse: impl FnOnce(&'next str) -> SyntaxTree<'next>,
    ) -> Result<SyntaxTree<'next>, SyntaxEditError> {
        let start = replaced.start;
        let old_suffix = self
            .source
            .get(replaced.end..)
            .ok_or(SyntaxEditError::InvalidEdit)?;
        let new_end = source
            .len()
            .checked_sub(old_suffix.len())
            .ok_or(SyntaxEditError::InvalidEdit)?;
        if self.source.get(start..replaced.end).is_none()
            || source.get(start..new_end).is_none()
            || self.source.get(..start) != source.get(..start)
            || source.get(new_end..) != Some(old_suffix)
        {
            return Err(SyntaxEditError::InvalidEdit);
        }

        let mut updated = parse(source);
        if updated.source != source {
            return Err(SyntaxEditError::SourceMismatch);
        }
        updated.token_origins.0.clear();
        let mut stable = matched_tokens(&self.root)
            .filter_map(|(index, span)| {
                let shifted = if span.end <= start {
                    span
                } else if span.start >= replaced.end {
                    Span {
                        start: new_end + (span.start - replaced.end),
                        end: new_end + (span.end - replaced.end),
                    }
                } else {
                    return None;
                };
                Some((index, shifted))
            })
            .peekable();

        let mut first_changed = TokenIndex(0);
        for (next, span) in matched_tokens(&updated.root) {
            let position = (span.start, span.end);
            while stable
                .peek()
                .is_some_and(|(_, span)| (span.start, span.end) < position)
            {
                stable.next();
            }
            if stable.peek().is_some_and(|(_, previous)| *previous == span) {
                let (old, _) = stable.next().unwrap();
                updated.token_origins.push(next, self.id_at(old));
                if old == next && next == first_changed && span.end <= start {
                    first_changed.0 += 1;
                }
            }
        }
        if first_changed.0 != 0 {
            updated.root = reuse_prefix(&self.root, &updated.root, first_changed, start);
        }
        Ok(updated)
    }
}

fn matched(token: &SyntaxToken) -> Option<(TokenIndex, Span)> {
    let index = token.index?;
    (token.kind == SyntaxTokenKind::Matched && token.span.start < token.span.end)
        .then_some((index, token.span))
}

enum Leaves<'a> {
    Positioned(std::slice::Iter<'a, SyntaxElement>),
    Relative(std::slice::Iter<'a, relative::Part>, Anchor),
}

impl<'a> Leaves<'a> {
    fn from_node(node: &'a GreenNode) -> Self {
        match &node.children {
            NodeChildren::Positioned(children) => Self::Positioned(children.iter()),
            NodeChildren::Relative { fragment, .. } => {
                Self::Relative(fragment.node.parts(), fragment.anchor)
            }
        }
    }
}

fn matched_tokens(root: &GreenNode) -> impl Iterator<Item = (TokenIndex, Span)> + '_ {
    let mut stack = vec![Leaves::from_node(root)];
    iter::from_fn(move || loop {
        let downstream = match stack.last_mut()? {
            Leaves::Positioned(children) => match children.next() {
                Some(SyntaxElement::Node(node)) => Some(Leaves::from_node(node)),
                Some(SyntaxElement::Token(token)) => {
                    if let Some(matched) = matched(token) {
                        return Some(matched);
                    }
                    continue;
                }
                Some(SyntaxElement::Error(_)) => continue,
                None => None,
            },
            Leaves::Relative(parts, anchor) => match parts.next() {
                Some(part) => {
                    let start = *anchor;
                    part.advance(anchor);
                    match part {
                        relative::Part::Node(node) => Some(Leaves::Relative(node.parts(), start)),
                        relative::Part::Token(_) => {
                            return Some((
                                start.token,
                                Span {
                                    start: start.byte,
                                    end: anchor.byte,
                                },
                            ))
                        }
                    }
                }
                None => None,
            },
        };
        if let Some(next) = downstream {
            stack.push(next);
        } else {
            stack.pop();
        }
    })
}

fn child_nodes(node: &GreenNode) -> impl DoubleEndedIterator<Item = &Arc<GreenNode>> {
    node.children().iter().filter_map(|child| match child {
        SyntaxElement::Node(node) => Some(node),
        _ => None,
    })
}

fn reuse_prefix(
    old: &Arc<GreenNode>,
    new: &Arc<GreenNode>,
    first_changed: TokenIndex,
    end: usize,
) -> Arc<GreenNode> {
    let key = |node: &GreenNode| {
        (
            node.kind,
            node.dependency.consumed.start,
            node.dependency.consumed.end,
        )
    };
    let reusable = |node: &GreenNode| {
        node.dependency.consumed.start < first_changed
            && node.dependency.consumed.end <= first_changed
            && node.dependency.inspected.end <= first_changed
    };
    let mut candidates = FxHashMap::default();
    let mut old_nodes = vec![old];
    while let Some(node) = old_nodes.pop() {
        if node.dependency.consumed.start >= first_changed {
            continue;
        }
        if reusable(node) {
            candidates.entry(key(node)).or_insert(node);
        }
        old_nodes.extend(child_nodes(node));
    }

    // Use an explicit postorder stack. A seed-grown rule can produce a tree
    // deeper than the runtime's limit on active rule calls.
    let mut pending = vec![(new, false)];
    let mut mapped = Vec::new();
    while let Some((node, children_ready)) = pending.pop() {
        if node.dependency.consumed.start >= first_changed {
            mapped.push(Arc::clone(node));
            continue;
        }
        if let Some(previous) = candidates.get(&key(node)).filter(|previous| {
            reusable(node)
                && previous.dependency == node.dependency
                && previous.shares_structure_with(node)
        }) {
            mapped.push(Arc::clone(previous));
            continue;
        }
        if !children_ready {
            pending.push((node, true));
            pending.extend(child_nodes(node).rev().map(|child| (child, false)));
            continue;
        }

        let start = mapped.len() - child_nodes(node).count();
        let children = &mapped[start..];
        let candidate = reusable(node)
            .then(|| candidates.get(&key(node)).copied())
            .flatten()
            .filter(|old| same_prefix_node(old, node, children, end));
        let replacement = if let Some(old) = candidate {
            Arc::clone(old)
        } else if child_nodes(node)
            .zip(children)
            .any(|(before, after)| !Arc::ptr_eq(before, after))
        {
            let mut children = children.iter();
            GreenNode::positioned(
                node.kind,
                node.dependency.clone(),
                node.children()
                    .iter()
                    .map(|child| match child {
                        SyntaxElement::Node(_) => {
                            SyntaxElement::Node(Arc::clone(children.next().unwrap()))
                        }
                        leaf => leaf.clone(),
                    })
                    .collect(),
            )
        } else {
            Arc::clone(node)
        };
        mapped.truncate(start);
        mapped.push(replacement);
    }
    mapped.pop().expect("the root was visited")
}

fn same_prefix_node(
    old: &GreenNode,
    new: &GreenNode,
    mut children: &[Arc<GreenNode>],
    end: usize,
) -> bool {
    old.dependency == new.dependency
        && old.children().len() == new.children().len()
        && old
            .children()
            .iter()
            .zip(new.children())
            .all(|(a, b)| match b {
                SyntaxElement::Node(_) => {
                    let (head, tail) = children.split_first().unwrap();
                    children = tail;
                    matches!(a, SyntaxElement::Node(old) if Arc::ptr_eq(old, head))
                }
                SyntaxElement::Token(token) => token.span.end <= end && a == b,
                SyntaxElement::Error(_) => a == b,
            })
}
