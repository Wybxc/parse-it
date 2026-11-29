use std::rc::Rc;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{spanned::Spanned, visit::Visit, visit_mut::VisitMut};

use crate::{
    hash::HashMap,
    syntax::{Atom, Capture, ParserMod, Part, Production},
    utils::RewriteSelfVisitor,
};

use super::{
    capture::{bindings_of, BindingId, CaptureShape, References, TypeExpr},
    core::{
        literal_bound, Bounds, Construction, EnvironmentSpec, ExternalId, Grammar, Kind,
        MemoPolicy, Node, Predicate, Rule, RuleId, Terminal,
    },
    summary::Analysis,
};

#[derive(Default)]
struct Builder<'a> {
    names: HashMap<syn::Ident, RuleId>,
    externals: HashMap<syn::Ident, ExternalId>,
    parse_macros: Rc<Vec<syn::Path>>,
    next_choice: u32,
    next_binding: usize,
    projected_arguments: Option<&'a ShapeCache>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Demand {
    Natural,
    Keep,
    Discard,
}

impl Demand {
    fn shape(self, natural: bool, ty: TypeExpr, span: Span) -> CaptureShape {
        if self == Self::Keep || (self == Self::Natural && natural) {
            CaptureShape::value(ty, span)
        } else {
            CaptureShape::default()
        }
    }
}

// Templates query the same elaborator before the runtime rule table is assigned.
// Only the typed captures are retained from this temporary Core expression.
pub(super) type ShapeCache = HashMap<(usize, usize), Option<Rc<CaptureShape>>>;

pub(super) fn project_captures(
    production: &Production,
    shapes: &ShapeCache,
) -> Option<CaptureShape> {
    let mut builder = Builder {
        projected_arguments: Some(shapes),
        ..Builder::default()
    };
    builder
        .production(production, Demand::Natural)
        .ok()
        .map(|node| node.captures)
}

impl ParserMod {
    pub fn compile(mut self) -> Result<Grammar, TokenStream> {
        super::templates::instantiate(&mut self).map_err(syn::Error::into_compile_error)?;
        self.elaborate()
    }

    fn elaborate(mut self) -> Result<Grammar, TokenStream> {
        let environment = EnvironmentSpec::from_items(&self.items);
        let mut names = HashMap::default();
        for (i, rule) in self.parsers.iter().enumerate() {
            if names.insert(rule.name.clone(), RuleId(i)).is_some() {
                return Err(rule.compile_error(syn::Error::new(
                    rule.name.span(),
                    format!("duplicate parser `{}`", rule.name),
                )));
            }
            if rule.rules.is_empty() {
                return Err(rule.compile_error(syn::Error::new(
                    rule.name.span(),
                    "parser must have at least one rule",
                )));
            }
        }
        let mut externals = HashMap::default();
        for (index, external) in self.externals.iter().enumerate() {
            if names.contains_key(&external.name)
                || externals
                    .insert(external.name.clone(), ExternalId(index))
                    .is_some()
            {
                return Err(syn::Error::new(
                    external.name.span(),
                    format!("duplicate parser `{}`", external.name),
                )
                .into_compile_error());
            }
        }
        let crate_name = match &self.config.crate_name {
            Some(crate_name) => quote!(#crate_name),
            None => quote!(::parse_it),
        };
        let mut builder = Builder {
            names,
            externals,
            parse_macros: self.config.parse_macros.clone(),
            ..Builder::default()
        };
        let mut rules = Vec::with_capacity(self.parsers.len());
        // Resolve before running the graph analyses so missing rules also get a use-site span.
        for rule in &self.parsers {
            let mut branches = Vec::with_capacity(rule.rules.len());
            for alt in &rule.rules {
                let body = builder
                    .production(&alt.production, Demand::Natural)
                    .map_err(|error| rule.compile_error(error))?;
                let mut action = alt.action.clone();
                let mut rewrite = RewriteSelfVisitor::new(builder.parse_macros.clone());
                rewrite.visit_expr_mut(&mut action);
                let predicate = alt.predicate.clone().map(|mut expression| {
                    let mut rewrite = RewriteSelfVisitor::new(builder.parse_macros.clone());
                    rewrite.visit_expr_mut(&mut expression);
                    let mut used_names = References::default();
                    used_names.visit_expr(&expression);
                    Predicate {
                        expression: Box::new(expression),
                        uses_aggregate: rewrite.referred_self,
                        used_names,
                    }
                });
                if environment.state {
                    let mut recognition_uses = References::default();
                    body.walk(&mut |node| node.own_runtime_references(&mut recognition_uses));
                    if let Some(predicate) = &predicate {
                        recognition_uses.visit_expr(&predicate.expression);
                    }
                    if alt.fallible {
                        recognition_uses.visit_expr(&action);
                    }
                    if recognition_uses.contains_name("state") {
                        return Err(rule.compile_error(syn::Error::new(alt.action.span(),
                            "construction state cannot drive recognition; declare a RecognitionState",
                        )));
                    }
                }
                let mut references = References::default();
                references.visit_expr(&action);
                let recognition_action =
                    environment.recognition && references.contains_name("recognition");

                branches.push(Node::new(
                    Kind::Construct(Construction {
                        body: Box::new(body),
                        predicate,
                        action: Box::new(action),
                        fallible: alt.fallible,
                        uses_aggregate: rewrite.referred_self,
                        used_names: references,
                        recognition_action,
                    }),
                    CaptureShape::value(TypeExpr::Rule(rule.name.clone()), alt.action.span()),
                    alt.action.span(),
                ));
            }
            rules.push(
                builder
                    .choice(branches, rule.name.span())
                    .map_err(|error| rule.compile_error(error))?,
            );
        }

        let recovery_points: Vec<_> = self
            .parsers
            .iter()
            .map(|rule| rule.recovery.is_some())
            .collect();
        let analysis = Analysis::new(&rules, &self.externals, environment, &recovery_points);
        let lint_warnings = self.lint_grammar(&analysis)?;
        let mut recursion = self.left_recursive_rules(&analysis)?;
        analysis
            .check_repetitions()
            .map_err(|(id, error)| self.parsers[id.0].compile_error(error))?;
        let auto_memo = self.config.optimize && !self.config.debug && !environment.transactional();
        let memo_policies = self
            .parsers
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                let id = RuleId(index);
                let eligible = auto_memo
                    && !recursion.recursive.contains(&id)
                    && analysis.call_count(id) > 1
                    && rule.parameters.is_empty();
                let effects = analysis.effects(id);
                MemoPolicy {
                    emit_failures: eligible && effects.emit.strict_memoizable(),
                    check_results: eligible && effects.check.strict_memoizable(),
                    replay_syntax: auto_memo
                        && !environment.active()
                        && !recursion.recursive.contains(&id)
                        && rule.parameters.is_empty()
                        && effects.check.strict_memoizable(),
                }
            })
            .collect::<Vec<_>>();
        if let Some(rule) = self.parsers.iter().find(|rule| {
            !rule.parameters.is_empty() && recursion.recursive.contains(&builder.names[&rule.name])
        }) {
            return Err(syn::Error::new(rule.name.span(),
                "left recursion in a rule with value parameters requires a parameter-aware memo policy",
            ).into_compile_error());
        }

        let mut iterative_prefixes = vec![0; rules.len()];
        recursion.groups.retain(|members| {
            if let &[id] = members.as_slice() {
                iterative_prefixes[id.0] = rules[id.0].iterative_prefix(id, &analysis);
                iterative_prefixes[id.0] == 0
            } else {
                true
            }
        });
        let mut membership = vec![None; rules.len()];
        for (group, members) in recursion.groups.iter().enumerate() {
            for (index, rule) in members.iter().enumerate() {
                membership[rule.0] = Some((group, index));
            }
        }

        let mut rules: Vec<_> = self
            .parsers
            .into_iter()
            .zip(rules)
            .map(|(rule, body)| {
                let id = builder.names[&rule.name];
                let left_recursive = recursion.recursive.contains(&id);
                let recursion_group = membership[id.0];
                let iterative_prefix = iterative_prefixes[id.0];
                Rule {
                    id,
                    left_recursive,
                    recursion_group,
                    iterative_prefix,
                    deferred: false,
                    memo: memo_policies[id.0],
                    display_name: rule.display_name(),
                    name: rule.name,
                    scope: rule.scope,
                    gates: rule.gates,
                    entry_name: rule.entry_name,
                    body,
                    recovery: rule.recovery,
                    label: rule.label,
                    vis: rule.vis,
                    output: rule.ty,
                    parameters: rule.parameters,
                }
            })
            .collect();

        if self.config.defer_actions && !environment.transactional() && !self.config.debug {
            super::derivation::select(&mut rules, environment, self.config.defer_recursive_only);
        }

        if environment.transactional() {
            if let Some(rule) = rules
                .iter()
                .find(|rule| rule.left_recursive && rule.iterative_prefix == 0)
            {
                return Err(syn::Error::new(
                    rule.name.span(),
                    "seed-growing left recursion with mutable state requires replayable effects",
                )
                .into_compile_error());
            }
        }

        self.modules[0].items = self.items;
        Ok(Grammar {
            attrs: self.attrs,
            crate_name,
            mod_name: self.mod_name,
            modules: self.modules,
            rules,
            recursion_groups: recursion.groups,
            externals: self.externals,
            lint_warnings,
            debug: self.config.debug,
            optimize: self.config.optimize,
            environment,
        })
    }
}

impl Builder<'_> {
    fn binding(&mut self) -> BindingId {
        let id = BindingId(self.next_binding);
        self.next_binding += 1;
        id
    }

    fn call(&mut self, name: &syn::Ident, arguments: Vec<syn::Expr>) -> syn::Result<Kind> {
        if self.projected_arguments.is_some() {
            let next = RuleId(self.names.len());
            let id = *self.names.entry(name.clone()).or_insert(next);
            return Ok(Kind::Call(id, arguments));
        }
        if let Some(&id) = self.names.get(name) {
            return Ok(Kind::Call(id, arguments));
        }
        if let Some(&id) = self.externals.get(name) {
            return Ok(Kind::External(id));
        }
        Err(syn::Error::new(
            name.span(),
            format!("Parser `{name}` not found"),
        ))
    }

    fn choice(&mut self, branches: Vec<Node>, span: Span) -> syn::Result<Node> {
        let first = &branches[0].captures;
        if let Some(mismatch) = branches
            .iter()
            .find(|branch| branch.captures.len() != first.len())
        {
            return Err(syn::Error::new(
                mismatch.span,
                format!(
                    "incompatible capture shape in alternative; expected {} value slots",
                    first.len()
                ),
            ));
        }
        let captures = CaptureShape::choice(&branches);
        let id = self.next_choice;
        self.next_choice += 1;
        Ok(Node::new(Kind::Choice { id, branches }, captures, span))
    }

    fn production(&mut self, production: &Production, demand: Demand) -> syn::Result<Node> {
        let mut parts = Vec::new();
        for part in production.parts() {
            let node = self.part(part, demand)?;
            // Parentheses around an unbound sequence are associative.
            match node.kind {
                Kind::Sequence(inner) => parts.extend(inner),
                _ => parts.push(node),
            }
        }
        Ok(Node::sequence(
            parts,
            production.parts.0.part.first_token_span(),
        ))
    }

    fn part(&mut self, part: &Part, demand: Demand) -> syn::Result<Node> {
        match &part.capture {
            Capture::Silent => self.atom(&part.part, Demand::Discard).map(Node::erase),
            Capture::NotSpecified => self.atom(&part.part, demand),
            Capture::Loud if demand == Demand::Discard => self.atom(&part.part, demand),
            Capture::Loud => self.atom(&part.part, Demand::Keep),
            Capture::Named(pattern, loud) => {
                let retained = if *loud || demand == Demand::Keep {
                    Demand::Keep
                } else {
                    Demand::Natural
                };
                let mut node = self.atom(&part.part, retained)?;
                if node.captures.is_empty() && retained != Demand::Keep {
                    node = self.atom(&part.part, Demand::Keep)?;
                }
                if node.captures.is_empty() {
                    return Err(syn::Error::new(
                        pattern.span(),
                        "this expression has no value to bind",
                    ));
                }
                let span = node.span;
                let captures = node.captures.bound(pattern.clone(), self.binding());
                Ok(Node::new(Kind::Bind(Box::new(node)), captures, span))
            }
        }
    }

    fn atom(&mut self, atom: &Atom, demand: Demand) -> syn::Result<Node> {
        let span = atom.first_token_span();
        let (kind, captures) = match atom {
            Atom::Empty(_) => (Kind::Empty, CaptureShape::default()),
            Atom::End(_) => (Kind::End, CaptureShape::default()),
            Atom::Cut(_) => (Kind::Cut, CaptureShape::default()),
            Atom::Expect(literal, strategy) => {
                let terminal = match literal {
                    syn::Lit::Char(literal) => Terminal::Character(literal.clone()),
                    syn::Lit::Str(literal) => Terminal::Literal(literal.clone()),
                    _ => {
                        return Err(syn::Error::new_spanned(
                            literal,
                            "Expect requires a character or string terminal",
                        ))
                    }
                };
                let site = self.next_choice;
                self.next_choice += 1;
                (
                    Kind::Expect {
                        site,
                        terminal,
                        strategy: *strategy,
                    },
                    CaptureShape::default(),
                )
            }
            Atom::List {
                args,
                required,
                trailing,
                ..
            } => {
                let item = self.production(&args[0], demand)?;
                let item = Box::new(if demand == Demand::Discard {
                    item.erase()
                } else {
                    item
                });
                let separator = Box::new(self.production(&args[1], Demand::Discard)?.erase());
                let captures = item.captures.repeated(false, span);
                (
                    Kind::List {
                        item,
                        separator,
                        required: *required,
                        trailing: *trailing,
                    },
                    captures,
                )
            }
            Atom::Terminal(syn::Lit::Char(literal)) => (
                Kind::Terminal(Terminal::Character(literal.clone())),
                demand.shape(false, TypeExpr::Character, span),
            ),
            Atom::Terminal(syn::Lit::Str(literal)) => (
                Kind::Terminal(Terminal::Literal(literal.clone())),
                demand.shape(false, TypeExpr::Lexeme, span),
            ),
            Atom::Terminal(literal) => {
                return Err(syn::Error::new(
                    literal.span(),
                    "expected a character or string terminal",
                ))
            }
            Atom::PatTerminal(pattern) => {
                let names = bindings_of(pattern);
                let mut shape = CaptureShape::default();
                for name in &names {
                    shape.extend(
                        &CaptureShape::value(TypeExpr::Unknown, name.span())
                            .bound(Box::new(syn::parse_quote!(#name)), self.binding()),
                    );
                }
                (
                    Kind::Terminal(Terminal::Pattern(Box::new(pattern.clone()), names)),
                    shape,
                )
            }
            Atom::TypePterminal(ty) => (
                Kind::Terminal(Terminal::Typed(Box::new(ty.clone()))),
                demand.shape(true, TypeExpr::Rust(Rc::new(ty.clone())), span),
            ),
            Atom::NonTerminal(name) => (
                self.call(name, Vec::new())?,
                demand.shape(true, TypeExpr::Rule(name.clone()), span),
            ),
            Atom::TemplateCall(name, ..) => {
                return Err(syn::Error::new(name.span(), "unresolved grammar template"))
            }
            Atom::ValueCall(name, arguments) => (
                self.call(name, arguments.clone())?,
                demand.shape(true, TypeExpr::Rule(name.clone()), span),
            ),
            Atom::Argument(argument) => {
                let discarded = demand == Demand::Discard;
                if let Some(shapes) = self.projected_arguments {
                    if discarded {
                        return Ok(Node::new(Kind::Empty, CaptureShape::default(), span));
                    }
                    if let Some(Some(shape)) =
                        shapes.get(&(argument.shape_scope, argument.identity))
                    {
                        let captures = (**shape).clone().into_argument(argument.slots.as_deref());
                        return Ok(Node::new(Kind::Empty, captures, span));
                    }
                }
                let body = self.production(
                    &argument.body,
                    if discarded { demand } else { Demand::Natural },
                )?;
                let body = Box::new(if discarded { body.erase() } else { body });
                let slots = (!discarded).then(|| argument.slots.as_deref()).flatten();
                let captures = body.captures.clone().into_argument(slots);
                let placed = argument.scope.map(|scope| {
                    let slots = argument.slots.as_deref().expect("scoped argument types");
                    (scope, Box::new(super::templates::materialized_type(slots)))
                });
                (
                    Kind::Argument {
                        body,
                        placed,
                        constraint: argument.constraint.clone(),
                    },
                    captures,
                )
            }
            Atom::Sub(body) => return self.production(body, demand),
            Atom::Choice(first, others) => {
                let branches = std::iter::once(&**first)
                    .chain(others)
                    .map(|body| {
                        let branch = self.production(body, demand)?;
                        Ok(if demand == Demand::Discard {
                            branch.erase()
                        } else {
                            branch
                        })
                    })
                    .collect::<syn::Result<_>>()?;
                return self.choice(branches, span);
            }
            Atom::Repeat(body) => return self.unbounded(body, demand, 0),
            Atom::Repeat1(body) => return self.unbounded(body, demand, 1),
            Atom::Bounded(body, min, max) => {
                if let (Some(min), Some(max)) =
                    (literal_bound(min), max.as_deref().and_then(literal_bound))
                {
                    if min > max {
                        return Err(syn::Error::new(
                            span,
                            "minimum repetition bound exceeds the maximum",
                        ));
                    }
                }
                return self.repeat(
                    body,
                    demand,
                    Bounds::Bounded {
                        min: min.clone(),
                        max: max.clone(),
                    },
                );
            }
            Atom::Optional(body) => return self.repeat(body, demand, Bounds::Optional),
            Atom::LookAhead(body) | Atom::LookAheadNot(body) => {
                let body = Box::new(self.atom(body, Demand::Discard)?.erase());
                (
                    Kind::Lookahead {
                        body,
                        positive: matches!(atom, Atom::LookAhead(_)),
                    },
                    CaptureShape::default(),
                )
            }
            Atom::SpanCapture(body, lexeme, _) => {
                if demand == Demand::Discard {
                    return self.production(body, demand).map(Node::erase);
                }
                let body = Box::new(if *lexeme {
                    self.production(body, Demand::Discard)?.erase()
                } else {
                    self.production(body, Demand::Natural)?
                });
                let ty = if *lexeme {
                    TypeExpr::Lexeme
                } else {
                    TypeExpr::Spanned(Rc::new(body.captures.materialized()))
                };
                (
                    Kind::WithSpan {
                        body,
                        lexeme: *lexeme,
                    },
                    CaptureShape::value(ty, span),
                )
            }
        };
        Ok(Node::new(kind, captures, span))
    }

    fn unbounded(&mut self, body: &Atom, demand: Demand, minimum: usize) -> syn::Result<Node> {
        self.repeat(body, demand, Bounds::Unbounded(minimum))
    }

    fn repeat(&mut self, body: &Atom, demand: Demand, bounds: Bounds) -> syn::Result<Node> {
        let body = self.atom(body, demand)?;
        let body = Box::new(if demand == Demand::Discard {
            body.erase()
        } else {
            body
        });
        let span = body.span;
        let captures = body
            .captures
            .repeated(matches!(bounds, Bounds::Optional), span);
        Ok(Node::new(Kind::Repeat { body, bounds }, captures, span))
    }
}

impl Atom {
    pub(super) fn first_token_span(&self) -> Span {
        match self {
            Self::Empty(span)
            | Self::End(span)
            | Self::Cut(span)
            | Self::SpanCapture(_, _, span) => *span,
            Self::Terminal(literal) | Self::Expect(literal, _) => literal.span(),
            Self::List { span, .. } => *span,
            Self::PatTerminal(pattern) => pattern.span(),
            Self::TypePterminal(ty) => ty.span(),
            Self::NonTerminal(name) | Self::ValueCall(name, _) | Self::TemplateCall(name, ..) => {
                name.span()
            }
            Self::Sub(body) | Self::Choice(body, _) => body.parts.0.part.first_token_span(),
            Self::Argument(argument) => argument.body.parts.0.part.first_token_span(),
            Self::Repeat(body)
            | Self::Repeat1(body)
            | Self::Optional(body)
            | Self::Bounded(body, ..)
            | Self::LookAhead(body)
            | Self::LookAheadNot(body) => body.first_token_span(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{Mod, ParseIt};

    #[test]
    fn repetition_rejects_lookahead_and_infallible_operands() {
        for (body, expected) in [
            (quote! { (&'a')* }, "must be able to consume input"),
            (quote! { (!'a')+ }, "must be able to consume input"),
            (quote! { ('a'?)* }, "must be able to fail"),
            (quote! { ('a'*)+ }, "must be able to fail"),
        ] {
            let input: ParseIt = syn::parse_quote! {
                #[parser]
                mod grammar {
                    Items -> () { #body => (), }
                }
            };
            let Some(Mod::Parser(grammar)) = input.mods.into_iter().next() else {
                panic!("expected a parser module");
            };
            let error = grammar.compile().err().expect("invalid repetition");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
