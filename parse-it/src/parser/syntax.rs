mod edit;

pub use edit::{SyntaxEditError, SyntaxTokenId};

use std::{ops::Range, sync::Arc};

use rustc_hash::FxHashMap;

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

/// An immutable node in the lossless tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreenNode {
    kind: &'static str,
    children: Box<[SyntaxElement]>,
    dependency: DependencyRange,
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
        &self.children
    }
}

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
    token_origins: FxHashMap<TokenIndex, SyntaxTokenId>,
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
            token_origins: FxHashMap::default(),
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
        Arc::new(GreenNode {
            kind: self.kind,
            children: self.children.into_boxed_slice(),
            dependency,
        })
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
