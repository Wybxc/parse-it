mod edit;
mod relative;

pub(super) use relative::{Anchor, Fragment};

pub use edit::{SyntaxEditError, SyntaxTokenId};

use std::{
    fmt,
    ops::Range,
    sync::{Arc, OnceLock},
};

use crate::{Diagnostic, Expected, Span};

use super::TokenIndex;

/// How this leaf participates in the concrete syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxTokenKind {
    /// A token matched by the grammar, including zero-width lexer tokens.
    Matched,
    /// Text between matched tokens, commonly whitespace or comments.
    Trivia,
    /// Original source discarded by an explicit recovery operation.
    Skipped,
    /// A token synthesized by recovery. Its source range is empty.
    Inserted(Expected),
    /// Remaining text after the parser could no longer continue.
    Unparsed,
}

/// A leaf referring to a byte range in the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxToken {
    /// Classification of the leaf.
    pub kind: SyntaxTokenKind,
    /// Original bytes covered by the leaf.
    pub span: Span,
    /// Index in the buffered lexer stream, when the leaf represents one event.
    pub index: Option<TokenIndex>,
}

/// One immutable child of a syntax node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxElement {
    /// A successfully selected rule invocation.
    Node(Arc<GreenNode>),
    /// Source text or a virtual token.
    Token(SyntaxToken),
    /// A committed recovery or parsing error.
    Error(Box<Diagnostic>),
}

/// An immutable node in the lossless tree, positioned in a particular source.
/// Traverse through [Self::children] and compare reuse with
/// [Self::shares_structure_with]. The storage layout and pointer identity
/// are implementation details.
pub struct GreenNode {
    kind: &'static str,
    children: NodeChildren,
    dependency: DependencyRange,
}

enum NodeChildren {
    Positioned(Box<[SyntaxElement]>),
    Relative {
        fragment: Fragment,
        positioned: OnceLock<Box<[SyntaxElement]>>,
    },
}

impl GreenNode {
    /// The originating rule's name, or `<source>` for the root.
    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// Events advanced over or inspected while recognizing this node.
    pub fn dependency(&self) -> &DependencyRange {
        &self.dependency
    }

    /// Children in parse and source order.
    pub fn children(&self) -> &[SyntaxElement] {
        match &self.children {
            NodeChildren::Positioned(children) => children,
            NodeChildren::Relative {
                fragment,
                positioned,
            } => positioned.get_or_init(|| {
                let mut anchor = fragment.anchor;
                fragment
                    .node
                    .parts()
                    .map(|part| {
                        let child = match part {
                            relative::Part::Node(node) => {
                                SyntaxElement::Node(Self::from_fragment(Fragment {
                                    anchor,
                                    node: node.clone(),
                                }))
                            }
                            relative::Part::Token(bytes) => {
                                SyntaxElement::Token(relative::token(anchor, *bytes))
                            }
                        };
                        part.advance(&mut anchor);
                        child
                    })
                    .collect()
            }),
        }
    }

    /// Whether two occurrences share immutable syntax storage, even if they
    /// have different byte spans and token indices.
    pub fn shares_structure_with(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        matches!((&self.children, &other.children),
            (NodeChildren::Relative { fragment: a, .. }, NodeChildren::Relative { fragment: b, .. })
                if Arc::ptr_eq(&a.node, &b.node))
    }

    fn positioned(
        kind: &'static str,
        dependency: DependencyRange,
        children: Box<[SyntaxElement]>,
    ) -> Arc<Self> {
        Arc::new(Self {
            kind,
            dependency,
            children: NodeChildren::Positioned(children),
        })
    }

    fn from_fragment(fragment: Fragment) -> Arc<Self> {
        Arc::new(Self {
            kind: fragment.node.kind,
            dependency: fragment.dependency(),
            children: NodeChildren::Relative {
                fragment,
                positioned: OnceLock::new(),
            },
        })
    }
}

impl Clone for GreenNode {
    fn clone(&self) -> Self {
        let children = match &self.children {
            NodeChildren::Positioned(children) => NodeChildren::Positioned(children.clone()),
            NodeChildren::Relative {
                fragment,
                positioned,
            } => NodeChildren::Relative {
                fragment: fragment.clone(),
                positioned: positioned.clone(),
            },
        };
        Self {
            kind: self.kind,
            dependency: self.dependency.clone(),
            children,
        }
    }
}

impl fmt::Debug for GreenNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GreenNode")
            .field("kind", &self.kind)
            .field("children", &self.children())
            .field("dependency", &self.dependency)
            .finish()
    }
}

impl PartialEq for GreenNode {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.dependency == other.dependency
            && self.children() == other.children()
    }
}

impl Eq for GreenNode {}

/// The input event ranges used by one syntax parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRange {
    /// Events passed by the committed parser cursor.
    pub consumed: Range<TokenIndex>,
    /// Events read by the lexer buffer, including speculative reads and EOF.
    pub inspected: Range<TokenIndex>,
}

/// A lossless source tree and the diagnostics from constructing it.
#[derive(Debug, Clone)]
pub struct SyntaxTree<'src> {
    source: &'src str,
    session: usize,
    token_origins: edit::TokenOrigins,
    root: Arc<GreenNode>,
    diagnostics: Vec<Diagnostic>,
    complete: bool,
}

impl<'src> SyntaxTree<'src> {
    pub(crate) fn session_identity(&self) -> usize {
        self.session
    }

    /// The original source, including skipped trivia and damaged text.
    pub fn source(&self) -> &'src str {
        self.source
    }

    /// The immutable source root. Cloning it shares its children.
    pub fn root(&self) -> &Arc<GreenNode> {
        &self.root
    }

    /// Diagnostics from committed repairs and any terminal failure.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Whether strict or recovered parsing reached the end.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// The consumed and inspected token ranges.
    pub fn dependency(&self) -> &DependencyRange {
        self.root.dependency()
    }

    pub(super) fn build(
        source: &'src str,
        session: usize,
        events: Vec<Event>,
        diagnostics: Vec<Diagnostic>,
        dependency: DependencyRange,
        complete: bool,
    ) -> Self {
        let mut builder = TreeBuilder {
            stack: vec![Frame::new("<source>")],
            offset: 0,
            last_token: None,
        };
        for event in events {
            match event {
                Event::Start(rule) => builder.stack.push(Frame::new(rule)),
                Event::Finish(dependency) => {
                    let node = builder
                        .stack
                        .pop()
                        .expect("a rule node is open")
                        .finish(dependency);
                    builder.push(SyntaxElement::Node(node));
                }
                Event::Token(token) => builder.token(token),
                Event::Fragment(fragment) => builder.fragment(fragment),
                Event::Error(error) => builder.push(SyntaxElement::Error(error)),
            }
        }
        if !complete {
            if let Some(error) = diagnostics.last() {
                builder.push(SyntaxElement::Error(Box::new(error.clone())));
            }
        }
        builder.fill(
            source.len(),
            if complete {
                SyntaxTokenKind::Trivia
            } else {
                SyntaxTokenKind::Unparsed
            },
        );
        let root = builder
            .stack
            .pop()
            .expect("source node remains open")
            .finish(dependency);
        debug_assert!(builder.stack.is_empty());
        Self {
            source,
            session,
            token_origins: edit::TokenOrigins::default(),
            root,
            diagnostics,
            complete,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Event {
    Start(&'static str),
    Finish(DependencyRange),
    Token(SyntaxToken),
    Fragment(Fragment),
    Error(Box<Diagnostic>),
}

struct Frame {
    kind: &'static str,
    children: Vec<SyntaxElement>,
}

impl Frame {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            children: Vec::new(),
        }
    }

    fn finish(self, dependency: DependencyRange) -> Arc<GreenNode> {
        GreenNode::positioned(self.kind, dependency, self.children.into_boxed_slice())
    }
}

struct TreeBuilder {
    stack: Vec<Frame>,
    offset: usize,
    last_token: Option<TokenIndex>,
}

impl TreeBuilder {
    fn push(&mut self, element: SyntaxElement) {
        self.stack
            .last_mut()
            .expect("source node is open")
            .children
            .push(element);
    }

    fn fragment(&mut self, fragment: Fragment) {
        if self.offset == fragment.anchor.byte
            && self
                .last_token
                .is_none_or(|last| last < fragment.anchor.token)
        {
            self.offset += fragment.node.bytes;
            if fragment.node.tokens != 0 {
                self.last_token = Some(TokenIndex(
                    fragment.anchor.token.0 + fragment.node.tokens - 1,
                ));
            }
            self.push(SyntaxElement::Node(GreenNode::from_fragment(fragment)));
            return;
        }

        // A caller can start tracing in the middle of a stream or commit an
        // overlapping fork. Apply the ordinary byte coverage rules in that case.
        let mut pending = vec![Event::Fragment(fragment)];
        while let Some(event) = pending.pop() {
            match event {
                Event::Fragment(fragment) => {
                    self.stack.push(Frame::new(fragment.node.kind));
                    pending.push(Event::Finish(fragment.dependency()));
                    let start = pending.len();
                    let mut anchor = fragment.anchor;
                    for part in fragment.node.parts() {
                        pending.push(match part {
                            relative::Part::Node(node) => Event::Fragment(Fragment {
                                anchor,
                                node: node.clone(),
                            }),
                            relative::Part::Token(bytes) => {
                                Event::Token(relative::token(anchor, *bytes))
                            }
                        });
                        part.advance(&mut anchor);
                    }
                    pending[start..].reverse();
                }
                Event::Finish(dependency) => {
                    let node = self
                        .stack
                        .pop()
                        .expect("a rule node is open")
                        .finish(dependency);
                    self.push(SyntaxElement::Node(node));
                }
                Event::Token(token) => self.token(token),
                Event::Start(_) | Event::Error(_) => unreachable!("strict character fragment"),
            }
        }
    }

    fn token(&mut self, mut token: SyntaxToken) {
        if let Some(index) = token.index {
            if self.last_token.is_some_and(|previous| index <= previous) {
                return;
            }
            self.last_token = Some(index);
        }
        // A handwritten parser can advance to a fork that began before its
        // current cursor. Earlier events may therefore already cover bytes.
        if token.span.start < token.span.end {
            if token.span.end <= self.offset {
                return;
            }
            token.span.start = token.span.start.max(self.offset);
        }
        self.fill(token.span.start, SyntaxTokenKind::Trivia);
        self.offset = self.offset.max(token.span.end);
        self.push(SyntaxElement::Token(token));
    }

    fn fill(&mut self, end: usize, kind: SyntaxTokenKind) {
        if end > self.offset {
            let span = Span {
                start: self.offset,
                end,
            };
            self.push(SyntaxElement::Token(SyntaxToken {
                kind,
                span,
                index: None,
            }));
            self.offset = end;
        }
    }
}
