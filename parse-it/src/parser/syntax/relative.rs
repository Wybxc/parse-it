//! Position-independent syntax for contiguous, strictly recognized character events.

use std::{slice, sync::Arc};

use crate::Span;

use super::{DependencyRange, Event, SyntaxToken, SyntaxTokenKind, TokenIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) struct Anchor {
    pub(in crate::parser) byte: usize,
    pub(in crate::parser) token: TokenIndex,
}

impl Anchor {
    pub(in crate::parser) fn advance(&mut self, bytes: usize, tokens: usize) {
        self.byte += bytes;
        self.token.0 += tokens;
    }
}

#[derive(Debug, Clone)]
pub(in crate::parser) struct Fragment {
    pub(in crate::parser) anchor: Anchor,
    pub(in crate::parser) node: Arc<RelativeNode>,
}

#[derive(Debug)]
pub(in crate::parser) struct RelativeNode {
    pub(in crate::parser) kind: &'static str,
    pub(in crate::parser) bytes: usize,
    pub(in crate::parser) tokens: usize,
    inspected: usize,
    children: Children,
}

#[derive(Debug)]
enum Children {
    Empty,
    One(Part),
    Many(Box<[Part]>),
}

#[derive(Debug)]
pub(in crate::parser) enum Part {
    Node(Arc<RelativeNode>),
    // Every leaf covers one nonempty character event. Store its byte length.
    Token(usize),
}

impl RelativeNode {
    pub(in crate::parser) fn parts(&self) -> slice::Iter<'_, Part> {
        match &self.children {
            Children::Empty => [].iter(),
            Children::One(part) => slice::from_ref(part).iter(),
            Children::Many(parts) => parts.iter(),
        }
    }
}

impl Fragment {
    pub(in crate::parser) fn freeze(
        name: &'static str,
        start: Anchor,
        end: Anchor,
        inspected: TokenIndex,
        events: &[Event],
    ) -> Option<Self> {
        let mut cursor = start;
        let mut root = Frame::new(name, start);
        let mut nested = Vec::new();
        for event in events {
            match event {
                Event::Start(name) => {
                    nested.push(root);
                    root = Frame::new(name, cursor);
                }
                Event::Finish(dependency) => {
                    if dependency.consumed != (root.start.token..cursor.token)
                        || dependency.inspected.start != root.start.token
                    {
                        return None;
                    }
                    let child = root.finish(cursor, dependency.inspected.end)?;
                    root = nested.pop()?;
                    root.parts.push(Part::Node(child));
                }
                Event::Token(token) => {
                    if token.kind != SyntaxTokenKind::Matched
                        || token.index != Some(cursor.token)
                        || token.span.start != cursor.byte
                        || token.span.end <= cursor.byte
                    {
                        return None;
                    }
                    let bytes = token.span.end - cursor.byte;
                    root.parts.push(Part::Token(bytes));
                    cursor.advance(bytes, 1);
                }
                Event::Fragment(child) => {
                    if child.anchor != cursor {
                        return None;
                    }
                    cursor.advance(child.node.bytes, child.node.tokens);
                    root.parts.push(Part::Node(child.node.clone()));
                }
                Event::Error(_) => return None,
            }
        }
        if !nested.is_empty() || cursor != end {
            return None;
        }
        Some(Self {
            anchor: start,
            node: root.finish(end, inspected)?,
        })
    }

    pub(in crate::parser) fn dependency(&self) -> DependencyRange {
        let start = self.anchor.token;
        DependencyRange {
            consumed: start..TokenIndex(start.0 + self.node.tokens),
            inspected: start..TokenIndex(start.0 + self.node.inspected),
        }
    }
}

impl Part {
    pub(in crate::parser) fn advance(&self, anchor: &mut Anchor) {
        match self {
            Self::Node(node) => anchor.advance(node.bytes, node.tokens),
            Self::Token(bytes) => anchor.advance(*bytes, 1),
        }
    }
}

pub(in crate::parser) fn token(anchor: Anchor, bytes: usize) -> SyntaxToken {
    SyntaxToken {
        kind: SyntaxTokenKind::Matched,
        span: Span {
            start: anchor.byte,
            end: anchor.byte + bytes,
        },
        index: Some(anchor.token),
    }
}

struct Frame {
    name: &'static str,
    start: Anchor,
    parts: Parts,
}

// Leaf rules can be stored in one shared allocation, including their token.
#[derive(Default)]
struct Parts {
    first: Option<Part>,
    rest: Vec<Part>,
}

impl Parts {
    fn push(&mut self, part: Part) {
        if !self.rest.is_empty() {
            self.rest.push(part);
        } else if let Some(first) = self.first.take() {
            self.rest.extend([first, part]);
        } else {
            self.first = Some(part);
        }
    }

    fn finish(self) -> Children {
        if !self.rest.is_empty() {
            Children::Many(self.rest.into_boxed_slice())
        } else if let Some(first) = self.first {
            Children::One(first)
        } else {
            Children::Empty
        }
    }
}

impl Frame {
    fn new(name: &'static str, start: Anchor) -> Self {
        Self {
            name,
            start,
            parts: Parts::default(),
        }
    }

    fn finish(self, end: Anchor, inspected: TokenIndex) -> Option<Arc<RelativeNode>> {
        Some(Arc::new(RelativeNode {
            kind: self.name,
            bytes: end.byte.checked_sub(self.start.byte)?,
            tokens: end.token.0.checked_sub(self.start.token.0)?,
            inspected: inspected.0.checked_sub(self.start.token.0)?,
            children: self.parts.finish(),
        }))
    }
}
