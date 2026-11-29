//! Resolved grammar operations with explicit, projected capture shapes.

use proc_macro2::{Span, TokenStream};

use crate::hash::HashSet;
use crate::syntax::{External, Parameter, Recovery, RepairStrategy};

use super::capture::{BindingId, CaptureShape, References};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct RuleId(pub(super) usize);

#[derive(Clone, Copy)]
pub(super) struct ExternalId(pub(super) usize);

#[derive(Default, Clone, Copy)]
pub(super) struct EnvironmentSpec {
    pub(super) context: bool,
    pub(super) state: bool,
    pub(super) recognition: bool,
}

impl EnvironmentSpec {
    pub(super) fn from_items(items: &[syn::Item]) -> Self {
        let mut result = Self::default();
        for item in items {
            if let syn::Item::Type(ty) = item {
                match ty.ident.to_string().as_str() {
                    "Context" => result.context = true,
                    "State" => result.state = true,
                    "RecognitionState" => result.recognition = true,
                    _ => {}
                }
            }
        }
        result
    }

    pub(super) fn active(self) -> bool {
        self.context || self.transactional()
    }

    pub(super) fn transactional(self) -> bool {
        self.state || self.recognition
    }
}

pub struct Grammar {
    pub(super) attrs: Vec<syn::Attribute>,
    pub(super) crate_name: TokenStream,
    pub(super) mod_name: syn::Ident,
    pub(super) modules: Vec<crate::syntax::RustModule>,
    pub(super) rules: Vec<Rule>,
    pub(super) recursion_groups: Vec<Vec<RuleId>>,
    pub(super) externals: Vec<External>,
    pub(super) lint_warnings: TokenStream,
    pub(super) debug: bool,
    pub(super) optimize: bool,
    pub(super) environment: EnvironmentSpec,
}

pub(super) struct Rule {
    pub(super) id: RuleId,
    pub(super) name: syn::Ident,
    pub(super) scope: usize,
    pub(super) gates: Vec<syn::Attribute>,
    pub(super) entry_name: Option<syn::Ident>,
    pub(super) display_name: syn::LitStr,
    pub(super) body: Node,
    pub(super) left_recursive: bool,
    pub(super) recursion_group: Option<(usize, usize)>,
    pub(super) iterative_prefix: usize,
    pub(super) deferred: bool,
    pub(super) memo: MemoPolicy,
    pub(super) recovery: Option<Recovery>,
    pub(super) label: Option<syn::LitStr>,
    pub(super) vis: syn::Visibility,
    pub(super) output: syn::Type,
    pub(super) parameters: Vec<Parameter>,
}

#[derive(Clone, Copy)]
pub(super) struct MemoPolicy {
    pub(super) emit_failures: bool,
    pub(super) check_results: bool,
    pub(super) replay_syntax: bool,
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

    pub(super) fn erase(self) -> Self {
        if self.captures.is_empty() {
            return self;
        }
        let span = self.span;
        Self::new(Kind::Erase(Box::new(self)), CaptureShape::default(), span)
    }

    pub(super) fn walk(&self, visit: &mut impl FnMut(&Self)) {
        visit(self);
        match &self.kind {
            Kind::Sequence(parts)
            | Kind::Choice {
                branches: parts, ..
            } => {
                for part in parts {
                    part.walk(visit);
                }
            }
            Kind::Repeat { body, .. }
            | Kind::Lookahead { body, .. }
            | Kind::WithSpan { body, .. }
            | Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body) => body.walk(visit),
            Kind::List {
                item, separator, ..
            } => {
                item.walk(visit);
                separator.walk(visit);
            }
            Kind::Construct(action) => action.body.walk(visit),
            _ => {}
        }
    }

    pub(super) fn constructs_recognition(&self) -> bool {
        let Kind::Choice { branches, .. } = &self.kind else {
            return false;
        };
        branches.iter().any(
            |branch| matches!(&branch.kind, Kind::Construct(action) if action.recognition_action),
        )
    }

    pub(super) fn iterative_prefix(
        &self,
        rule: RuleId,
        analysis: &super::summary::Analysis<'_>,
    ) -> usize {
        let Kind::Choice { branches, .. } = &self.kind else {
            return 0;
        };
        let prefix = branches
            .iter()
            .take_while(|branch| branch.iterative_suffix(rule).is_some())
            .count();
        if prefix == 0
            || prefix == branches.len()
            || branches[prefix..].iter().any(|branch| {
                analysis
                    .left_calls(branch)
                    .iter()
                    .any(|call| call.target == rule)
            })
        {
            return 0;
        }
        prefix
    }

    pub(super) fn iterative_suffix(&self, rule: RuleId) -> Option<(&Construction, &[Node])> {
        let Kind::Construct(construction) = &self.kind else {
            return None;
        };
        let Kind::Sequence(parts) = &construction.body.kind else {
            return None;
        };
        let (head, suffix) = parts.split_first()?;
        let head_call = match &head.kind {
            Kind::Bind(body) => &body.kind,
            kind => kind,
        };
        if !matches!(head_call, Kind::Call(id, args) if *id == rule && args.is_empty())
            || head.captures.len() != 1
            || construction.predicate.is_some()
            || construction.fallible
            || !suffix
                .first()
                .is_some_and(|part| matches!(part.kind, Kind::Terminal(_)))
            || suffix.iter().any(|part| part.calls(rule))
            || suffix.iter().any(Node::uses_runtime_values)
        {
            return None;
        }
        Some((construction, suffix))
    }

    fn uses_runtime_values(&self) -> bool {
        let mut references = References::default();
        self.runtime_references(&mut references);
        !references.is_empty()
    }

    pub(super) fn own_runtime_references(&self, references: &mut References) {
        use syn::visit::Visit;

        match &self.kind {
            Kind::Call(_, arguments) => {
                for argument in arguments {
                    references.visit_expr(argument);
                }
            }
            Kind::Repeat {
                bounds: Bounds::Bounded { min, max },
                ..
            } => {
                references.visit_expr(min);
                if let Some(max) = max {
                    references.visit_expr(max);
                }
            }
            _ => {}
        }
    }

    pub(super) fn runtime_references(&self, references: &mut References) {
        self.own_runtime_references(references);
        match &self.kind {
            Kind::Repeat { body, .. } => body.runtime_references(references),
            Kind::Sequence(parts) => {
                let mut free = References::default();
                for part in parts.iter().rev() {
                    if !free.is_empty() {
                        for name in part.captures.names() {
                            free.remove(&name);
                        }
                    }
                    part.runtime_references(&mut free);
                }
                references.extend(&free);
            }
            Kind::Choice { branches, .. } => {
                for part in branches {
                    part.runtime_references(references);
                }
            }
            Kind::Lookahead { body, .. }
            | Kind::WithSpan { body, .. }
            | Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body) => {
                body.runtime_references(references);
            }
            Kind::List {
                item, separator, ..
            } => {
                item.runtime_references(references);
                separator.runtime_references(references);
            }
            Kind::Construct(action) => action.body.runtime_references(references),
            _ => {}
        }
    }

    fn calls(&self, searched: RuleId) -> bool {
        match &self.kind {
            Kind::Call(rule, _) => *rule == searched,
            Kind::Sequence(parts)
            | Kind::Choice {
                branches: parts, ..
            } => parts.iter().any(|node| node.calls(searched)),
            Kind::Repeat { body, .. }
            | Kind::Lookahead { body, .. }
            | Kind::WithSpan { body, .. }
            | Kind::Argument { body, .. }
            | Kind::Erase(body)
            | Kind::Bind(body) => body.calls(searched),
            Kind::List {
                item, separator, ..
            } => item.calls(searched) || separator.calls(searched),
            Kind::Construct(action) => action.body.calls(searched),
            _ => false,
        }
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
#[derive(PartialEq)]
pub(super) enum Bounds {
    Optional,
    Unbounded(usize),
    Bounded {
        min: Box<syn::Expr>,
        max: Option<Box<syn::Expr>>,
    },
}

impl Bounds {
    pub(super) fn minimum(&self) -> Option<usize> {
        match self {
            Self::Optional => Some(0),
            Self::Unbounded(min) => Some(*min),
            Self::Bounded { min, .. } => literal_bound(min),
        }
    }

    pub(super) fn maximum(&self) -> Option<usize> {
        match self {
            Self::Optional => Some(1),
            Self::Unbounded(_) => None,
            Self::Bounded { min, max } => literal_bound(max.as_ref().unwrap_or(min)),
        }
    }
}

pub(super) fn literal_bound(expr: &syn::Expr) -> Option<usize> {
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Int(literal),
        ..
    }) = expr
    else {
        return None;
    };
    literal.base10_parse().ok()
}

pub(super) enum Kind {
    Empty,
    End,
    Cut,
    Expect {
        site: u32,
        terminal: Terminal,
        strategy: RepairStrategy,
    },
    Terminal(Terminal),
    Call(RuleId, Vec<syn::Expr>),
    External(ExternalId),
    Sequence(Vec<Node>),
    Choice {
        id: u32,
        branches: Vec<Node>,
    },
    Repeat {
        body: Box<Node>,
        bounds: Bounds,
    },
    Lookahead {
        body: Box<Node>,
        positive: bool,
    },
    List {
        item: Box<Node>,
        separator: Box<Node>,
        required: bool,
        trailing: bool,
    },
    WithSpan {
        body: Box<Node>,
        lexeme: bool,
    },
    Argument {
        body: Box<Node>,
        placed: Option<(usize, Box<syn::Type>)>,
        constraint: Option<Box<syn::Type>>,
    },
    Bind(Box<Node>),
    Erase(Box<Node>),
    Construct(Construction),
}

pub(super) struct Construction {
    pub(super) body: Box<Node>,
    pub(super) predicate: Option<Predicate>,
    pub(super) action: Box<syn::Expr>,
    pub(super) fallible: bool,
    pub(super) uses_aggregate: bool,
    pub(super) used_names: References,
    pub(super) recognition_action: bool,
}

impl Construction {
    pub(super) fn capture_reads(&self) -> (bool, References) {
        let mut names = self.used_names.clone();
        let mut aggregate = self.uses_aggregate;
        if let Some(predicate) = &self.predicate {
            names.extend(&predicate.used_names);
            aggregate |= predicate.uses_aggregate;
        }
        (aggregate, names)
    }
}

/// Recognition and output are separate uses. Only the lowering chooses when
/// to compute a value, and it retains lexical binding identity at that point.
pub(super) struct CaptureDemand {
    pub(super) recognition: bool,
    pub(super) output: bool,
    pub(super) later: HashSet<BindingId>,
    pub(super) predicate: HashSet<BindingId>,
    pub(super) action: HashSet<BindingId>,
}

pub(super) fn sequence_demands(
    parts: &[Node],
    construction: Option<&Construction>,
) -> Vec<CaptureDemand> {
    let predicate = construction.and_then(|action| action.predicate.as_ref());
    let mut predicate_reads = predicate.map(|p| p.used_names.clone()).unwrap_or_default();
    let mut action_reads = construction
        .map(|action| action.used_names.clone())
        .unwrap_or_default();
    let predicate_aggregate = predicate.is_some_and(|p| p.uses_aggregate);
    let action_aggregate = construction.is_none_or(|action| action.uses_aggregate);
    let action_recognizes =
        construction.is_some_and(|action| action.fallible || action.recognition_action);
    let mut subsequent = References::default();
    let mut demands = Vec::with_capacity(parts.len());
    for part in parts.iter().rev() {
        let later = part.captures.take_bindings(&mut subsequent);
        let predicate = part.captures.take_bindings(&mut predicate_reads);
        let action = part.captures.take_bindings(&mut action_reads);
        let has_value = !part.captures.is_empty();
        let output = has_value && (action_aggregate || !action.is_empty());
        demands.push(CaptureDemand {
            recognition: !later.is_empty()
                || !predicate.is_empty()
                || (has_value && predicate_aggregate)
                || (action_recognizes && output),
            output,
            later,
            predicate,
            action,
        });
        part.runtime_references(&mut subsequent);
    }
    demands.reverse();
    demands
}

pub(super) struct Predicate {
    pub(super) expression: Box<syn::Expr>,
    pub(super) uses_aggregate: bool,
    pub(super) used_names: References,
}
