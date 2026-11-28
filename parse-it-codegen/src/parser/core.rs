//! Resolved grammar operations with explicit, projected capture shapes.

use proc_macro2::{Span, TokenStream};

use crate::syntax::Recovery;

use super::capture::{CaptureShape, References};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct RuleId(pub(super) usize);

pub struct Grammar {
    pub(super) attrs: Vec<syn::Attribute>,
    pub(super) crate_name: TokenStream,
    pub(super) mod_name: syn::Ident,
    pub(super) items: Vec<syn::Item>,
    pub(super) rules: Vec<Rule>,
    pub(super) lint_warnings: TokenStream,
    pub(super) debug: bool,
}

pub(super) struct Rule {
    pub(super) id: RuleId,
    pub(super) name: syn::Ident,
    pub(super) body: Node,
    pub(super) left_recursive: bool,
    pub(super) recovery: Option<Recovery>,
    pub(super) vis: syn::Visibility,
    pub(super) output: syn::Type,
}

pub(super) struct Node {
    pub(super) kind: Kind,
    pub(super) captures: CaptureShape,
    pub(super) span: Span,
}

impl Node {
    pub(super) fn new(kind: Kind, captures: CaptureShape, span: Span) -> Self {
        Self {
            kind,
            captures,
            span,
        }
    }

    pub(super) fn sequence(parts: Vec<Self>, span: Span) -> Self {
        let mut shape = CaptureShape::default();
        for part in &parts {
            shape.extend(&part.captures);
        }
        Self::new(Kind::Sequence(parts), shape, span)
    }
}

pub(super) enum Terminal {
    Character(syn::LitChar),
    Literal(syn::LitStr),
    Pattern(Box<syn::Pat>, Vec<syn::Ident>),
    Typed(Box<syn::Type>),
}

/// The same repeat operation serves optional, variable- and fixed-length matches.
/// The optional spelling keeps its distinct materialization and strict probe.
pub(super) enum Bounds {
    Optional,
    Unbounded(usize),
    Bounded {
        min: Box<syn::Expr>,
        max: Option<Box<syn::Expr>>,
    },
}

pub(super) enum Kind {
    Empty,
    End,
    Cut,
    Terminal(Terminal),
    Call(RuleId),
    Sequence(Vec<Node>),
    Choice { id: u32, branches: Vec<Node> },
    Repeat { body: Box<Node>, bounds: Bounds },
    Lookahead { body: Box<Node>, positive: bool },
    WithSpan { body: Box<Node>, lexeme: bool },
    Bind(Box<Node>),
    Construct(Construction),
}

pub(super) struct Construction {
    pub(super) body: Box<Node>,
    pub(super) predicate: Option<Box<syn::Expr>>,
    pub(super) action: Box<syn::Expr>,
    pub(super) fallible: bool,
    pub(super) uses_aggregate: bool,
    pub(super) used_names: References,
}
