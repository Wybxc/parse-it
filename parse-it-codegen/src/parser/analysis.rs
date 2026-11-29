use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;

use crate::{
    hash::{HashMap, HashSet},
    syntax::{Atom, Library, LintLevel, ParserMod, Production},
};

use super::{
    core::{Kind, Node, RuleId},
    frontend::literal_bound,
    summary::{Analysis, Approximation},
};

struct LeftCall {
    name: syn::Ident,
    in_lookahead: bool,
}

pub(super) struct RecursionAnalysis {
    pub(super) recursive: HashSet<RuleId>,
    pub(super) groups: Vec<Vec<RuleId>>,
}

impl ParserMod {
    pub(super) fn left_recursive_rules(
        &self,
        analysis: &Analysis<'_>,
    ) -> Result<RecursionAnalysis, TokenStream> {
        let nullable = self
            .parsers
            .iter()
            .enumerate()
            .filter(|(index, _)| analysis.nullable(RuleId(*index)) != Approximation::Impossible)
            .map(|(_, parser)| parser.name.clone())
            .chain(
                self.externals
                    .iter()
                    .filter(|rule| !rule.consumes)
                    .map(|rule| rule.name.clone()),
            )
            .collect();
        let names: HashMap<_, _> = self
            .parsers
            .iter()
            .enumerate()
            .map(|(index, parser)| (&parser.name, RuleId(index)))
            .collect();
        let graph: Vec<Vec<_>> =
            self.parsers
                .iter()
                .map(|parser| {
                    let mut calls = Vec::new();
                    collect_left_calls(
                        parser.rules.iter().map(|rule| {
                            (&rule.production, rule.predicate.is_none() && !rule.fallible)
                        }),
                        &nullable,
                        false,
                        &mut calls,
                    );
                    calls
                        .into_iter()
                        .filter_map(|call| names.get(&call.name).map(|&target| (target, call)))
                        .collect()
                })
                .collect();

        let mut recursive = HashSet::default();
        let mut groups = Vec::new();
        let mut owners = vec![0; graph.len()];
        let components = Components::of(&graph);
        for (index, component) in components.iter().enumerate() {
            for &member in component {
                owners[member.0] = index;
            }
        }
        for component in components {
            for &member in &component {
                for (target, call) in &graph[member.0] {
                    if owners[member.0] == owners[target.0] {
                        if call.in_lookahead {
                            return Err(syn::Error::new(
                                call.name.span(),
                                "left recursion through lookahead is not supported",
                            )
                            .to_compile_error());
                        }
                        recursive.insert(member);
                    }
                }
            }
            if component.len() > 1 {
                groups.push(component);
            }
        }

        if let Some((_, parser)) = self
            .parsers
            .iter()
            .enumerate()
            .find(|(index, _)| analysis.productive(RuleId(*index)) == Approximation::Impossible)
        {
            return Err(parser.compile_error(syn::Error::new(
                parser.name.span(),
                format!("parser `{}` has no nonrecursive base case", parser.name),
            )));
        }

        Ok(RecursionAnalysis { recursive, groups })
    }

    pub(super) fn lint_grammar(&self, rules: &[Node]) -> Result<TokenStream, TokenStream> {
        let mut warnings = TokenStream::new();
        let mut errors = TokenStream::new();
        let mut report = |level, span, lint: &str, message: &str| {
            let message = format!("{message} [{lint}]");
            match level {
                LintLevel::Allow => {}
                LintLevel::Warn => warnings.extend(quote_spanned! { span =>
                    const _: () = {
                        #[deprecated(note = #message)]
                        const GRAMMAR_LINT: () = ();
                        GRAMMAR_LINT
                    };
                }),
                LintLevel::Deny => errors.extend(syn::Error::new(span, message).to_compile_error()),
            }
        };
        let roots: Vec<_> = self
            .parsers
            .iter()
            .enumerate()
            .filter(|(_, rule)| !matches!(rule.vis, syn::Visibility::Inherited))
            .map(|(index, _)| RuleId(index))
            .collect();
        let mut reachable = vec![false; rules.len()];
        let mut pending = roots.clone();
        while let Some(id) = pending.pop() {
            if std::mem::replace(&mut reachable[id.0], true) {
                continue;
            }
            rules[id.0].walk(&mut |node| {
                if let Kind::Call(callee, _) = node.kind {
                    pending.push(callee);
                }
            });
        }
        let global = self.config.lint_overrides;
        let default = self.config.lints;
        for (index, parser) in self.parsers.iter().enumerate() {
            let local = parser.lints;
            let shadowing = local
                .shadowed_alternative
                .or(global.shadowed_alternative)
                .unwrap_or(default);
            if !matches!(shadowing, LintLevel::Allow) {
                inspect_alternatives(
                    parser
                        .rules
                        .iter()
                        .map(|rule| (&rule.production, rule.predicate.is_none() && !rule.fallible)),
                    &mut |span| {
                        report(
                            shadowing,
                            span,
                            "shadowed_alternative",
                            "unreachable grammar alternative is shadowed by an earlier one",
                        )
                    },
                );
            }
            if !roots.is_empty()
                && !reachable[index]
                && !parser.name.to_string().starts_with("__ParseItInstance")
            {
                let level = local.unused_rule.or(global.unused_rule).unwrap_or(default);
                report(
                    level,
                    parser.name.span(),
                    "unused_rule",
                    &format!(
                        "rule `{}` is unreachable from a public parser",
                        parser.display_name().value()
                    ),
                );
            }
            let captures = local
                .unused_capture
                .or(global.unused_capture)
                .unwrap_or(default);
            if !matches!(captures, LintLevel::Allow) {
                rules[index].walk(&mut |node| {
                    let Kind::Construct(action) = &node.kind else {
                        return;
                    };
                    if action.uses_aggregate {
                        return;
                    }
                    let mut uses = action.used_names.clone();
                    action.body.runtime_references(&mut uses);
                    for name in action.body.captures.names() {
                        if !name.to_string().starts_with('_') && !uses.contains(&name) {
                            report(
                                captures,
                                name.span(),
                                "unused_capture",
                                &format!("capture `{name}` is unused"),
                            );
                        }
                    }
                });
            }
        }
        if errors.is_empty() {
            Ok(warnings)
        } else {
            Err(errors)
        }
    }
}

struct Components<'a> {
    graph: &'a [Vec<(RuleId, LeftCall)>],
    positions: Vec<Option<usize>>,
    low: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<RuleId>,
    next: usize,
    groups: Vec<Vec<RuleId>>,
}

impl<'a> Components<'a> {
    fn of(graph: &'a [Vec<(RuleId, LeftCall)>]) -> Vec<Vec<RuleId>> {
        let mut search = Self {
            graph,
            positions: vec![None; graph.len()],
            low: vec![0; graph.len()],
            on_stack: vec![false; graph.len()],
            stack: Vec::new(),
            next: 0,
            groups: Vec::new(),
        };
        for id in 0..graph.len() {
            if search.positions[id].is_none() {
                search.visit(RuleId(id));
            }
        }
        search.groups
    }

    fn visit(&mut self, rule: RuleId) {
        let index = rule.0;
        let position = self.next;
        self.next += 1;
        self.positions[index] = Some(position);
        self.low[index] = position;
        self.on_stack[index] = true;
        self.stack.push(rule);

        for &(target, _) in &self.graph[index] {
            if let Some(position) = self.positions[target.0] {
                if self.on_stack[target.0] {
                    self.low[index] = self.low[index].min(position);
                }
            } else {
                self.visit(target);
                self.low[index] = self.low[index].min(self.low[target.0]);
            }
        }

        if self.low[index] == position {
            let mut group = Vec::new();
            loop {
                let member = self
                    .stack
                    .pop()
                    .expect("component root remains on the stack");
                self.on_stack[member.0] = false;
                group.push(member);
                if member == rule {
                    break;
                }
            }
            group.sort_unstable_by_key(|member| member.0);
            self.groups.push(group);
        }
    }
}

fn collect_left_calls<'a>(
    alternatives: impl Iterator<Item = (&'a Production, bool)>,
    nullable: &HashSet<syn::Ident>,
    in_lookahead: bool,
    calls: &mut Vec<LeftCall>,
) {
    let mut previous: Vec<&Production> = Vec::new();
    for (production, can_preempt) in alternatives {
        if previous.iter().any(|earlier| earlier.shadows(production)) {
            continue;
        }
        for part in production.parts() {
            part.part.collect_left_calls(nullable, in_lookahead, calls);
            if !part.part.can_match_empty(nullable) {
                break;
            }
        }
        if can_preempt {
            if production.is_infallible() {
                break;
            }
            previous.push(production);
        }
    }
}

fn inspect_alternatives<'a>(
    alternatives: impl Iterator<Item = (&'a Production, bool)>,
    on_shadow: &mut impl FnMut(Span),
) {
    let mut previous: Vec<&Production> = Vec::new();
    for (production, can_preempt) in alternatives {
        if previous.iter().any(|earlier| earlier.shadows(production)) {
            on_shadow(production.parts.0.part.first_token_span());
        }
        for part in production.parts() {
            part.part.inspect_choices(on_shadow);
        }
        if can_preempt {
            previous.push(production);
        }
    }
}

impl Production {
    fn can_match_empty(&self, nullable: &HashSet<syn::Ident>) -> bool {
        self.parts().all(|part| part.part.can_match_empty(nullable))
    }

    fn shadows(&self, later: &Self) -> bool {
        let mut later = later.parts();
        self.is_infallible()
            || self.parts().all(|part| {
                later
                    .next()
                    .is_some_and(|other| part.part.same_as(&other.part))
            })
    }

    fn same_as(&self, other: &Self) -> bool {
        self.parts.1.len() == other.parts.1.len()
            && self
                .parts()
                .zip(other.parts())
                .all(|(a, b)| a.part.same_as(&b.part))
    }
}

impl Atom {
    // Predicates are treated as potentially successful empty matches.
    fn can_match_empty(&self, nullable: &HashSet<syn::Ident>) -> bool {
        match self {
            Self::Empty(_) | Self::End(_) | Self::Cut(_) => true,
            Self::Library(library, args, _) => match library {
                Library::Separated { required, .. } => !required,
                Library::ManyUntil => args[1].can_match_empty(nullable),
                _ => args.iter().all(|body| body.can_match_empty(nullable)),
            },
            Self::NonTerminal(name) | Self::ValueCall(name, _) => nullable.contains(name),
            Self::Sub(production) | Self::SpanCapture(production, ..) => {
                production.can_match_empty(nullable)
            }
            Self::Choice(first, rest) => {
                first.can_match_empty(nullable) || rest.iter().any(|p| p.can_match_empty(nullable))
            }
            Self::Bounded(atom, min, _) => {
                literal_bound(min).unwrap_or(0) == 0 || atom.can_match_empty(nullable)
            }
            Self::Repeat(_) | Self::Optional(_) | Self::LookAhead(_) | Self::LookAheadNot(_) => {
                true
            }
            _ => false,
        }
    }

    fn collect_left_calls(
        &self,
        nullable: &HashSet<syn::Ident>,
        in_lookahead: bool,
        calls: &mut Vec<LeftCall>,
    ) {
        match self {
            Self::Library(library, args, _) => match library {
                Library::Separated { .. } => collect_left_calls(
                    std::iter::once((&args[0], true)),
                    nullable,
                    in_lookahead,
                    calls,
                ),
                Library::ManyUntil => {
                    collect_left_calls(std::iter::once((&args[1], true)), nullable, true, calls);
                    collect_left_calls(
                        args.iter().map(|body| (body, false)),
                        nullable,
                        in_lookahead,
                        calls,
                    );
                }
                _ => {
                    for body in args {
                        collect_left_calls(
                            std::iter::once((body, true)),
                            nullable,
                            in_lookahead,
                            calls,
                        );
                        if !body.can_match_empty(nullable) {
                            break;
                        }
                    }
                }
            },
            Self::NonTerminal(name) | Self::ValueCall(name, _) => calls.push(LeftCall {
                name: name.clone(),
                in_lookahead,
            }),
            Self::Sub(production) | Self::SpanCapture(production, ..) => {
                collect_left_calls(
                    std::iter::once((&**production, true)),
                    nullable,
                    in_lookahead,
                    calls,
                );
            }
            Self::Choice(first, rest) => collect_left_calls(
                std::iter::once((&**first, true)).chain(rest.iter().map(|p| (p, true))),
                nullable,
                in_lookahead,
                calls,
            ),
            Self::Bounded(atom, min, max)
                if literal_bound(max.as_deref().unwrap_or(min)) != Some(0) =>
            {
                atom.collect_left_calls(nullable, in_lookahead, calls);
            }
            Self::Repeat(atom) | Self::Repeat1(atom) | Self::Optional(atom) => {
                atom.collect_left_calls(nullable, in_lookahead, calls);
            }
            Self::LookAhead(atom) | Self::LookAheadNot(atom) => {
                atom.collect_left_calls(nullable, true, calls);
            }
            _ => {}
        }
    }

    fn inspect_choices(&self, on_shadow: &mut impl FnMut(Span)) {
        match self {
            Self::Library(_, args, _) => {
                for body in args {
                    inspect_alternatives(std::iter::once((body, true)), on_shadow);
                }
            }
            Self::Sub(production) | Self::SpanCapture(production, ..) => {
                inspect_alternatives(std::iter::once((&**production, true)), on_shadow)
            }
            Self::Choice(first, rest) => {
                inspect_alternatives(
                    std::iter::once((&**first, true)).chain(rest.iter().map(|p| (p, true))),
                    on_shadow,
                );
            }
            Self::Repeat(atom)
            | Self::Repeat1(atom)
            | Self::Optional(atom)
            | Self::Bounded(atom, ..)
            | Self::LookAhead(atom)
            | Self::LookAheadNot(atom) => atom.inspect_choices(on_shadow),
            _ => {}
        }
    }

    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Empty(_), Self::Empty(_))
            | (Self::End(_), Self::End(_))
            | (Self::Cut(_), Self::Cut(_)) => true,
            (Self::Terminal(syn::Lit::Char(a)), Self::Terminal(syn::Lit::Char(b))) => {
                a.value() == b.value()
            }
            (Self::Terminal(syn::Lit::Str(a)), Self::Terminal(syn::Lit::Str(b))) => {
                a.value() == b.value()
            }
            (Self::Terminal(syn::Lit::Char(ch)), Self::Terminal(syn::Lit::Str(text)))
            | (Self::Terminal(syn::Lit::Str(text)), Self::Terminal(syn::Lit::Char(ch))) => {
                let text = text.value();
                text.len() == ch.value().len_utf8() && text.starts_with(ch.value())
            }
            (Self::Library(a, args_a, _), Self::Library(b, args_b, _)) => {
                a == b && args_a.iter().zip(args_b).all(|(a, b)| a.same_as(b))
            }
            (Self::NonTerminal(a), Self::NonTerminal(b)) => a == b,
            (Self::ValueCall(a, args_a), Self::ValueCall(b, args_b)) => a == b && args_a == args_b,
            (Self::Expect(a, sa), Self::Expect(b, sb)) => a == b && sa == sb,
            (Self::PatTerminal(a), Self::PatTerminal(b)) => a == b,
            (Self::TypePterminal(a), Self::TypePterminal(b)) => a == b,
            (Self::Sub(a), Self::Sub(b)) | (Self::SpanCapture(a, ..), Self::SpanCapture(b, ..)) => {
                a.same_as(b)
            }
            (Self::Bounded(a, min_a, max_a), Self::Bounded(b, min_b, max_b)) => {
                min_a == min_b && max_a == max_b && a.same_as(b)
            }
            (Self::Choice(a, rest_a), Self::Choice(b, rest_b)) => {
                a.same_as(b)
                    && rest_a.len() == rest_b.len()
                    && rest_a.iter().zip(rest_b).all(|(a, b)| a.same_as(b))
            }
            (Self::Repeat(a), Self::Repeat(b))
            | (Self::Repeat1(a), Self::Repeat1(b))
            | (Self::Optional(a), Self::Optional(b))
            | (Self::LookAhead(a), Self::LookAhead(b))
            | (Self::LookAheadNot(a), Self::LookAheadNot(b)) => a.same_as(b),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    use crate::syntax::{Mod, ParseIt, ParserMod};

    fn grammar(options: TokenStream, rules: TokenStream) -> ParserMod {
        let input: ParseIt = syn::parse_quote! {
            #[parser]
            #options
            mod grammar { #rules }
        };
        let Some(Mod::Parser(grammar)) = input.mods.into_iter().next() else {
            panic!("expected a parser module");
        };
        grammar
    }

    #[test]
    fn structural_lints_point_out_invalid_rules_even_when_advice_is_disabled() {
        let invalid = [
            (
                quote! { A -> () { 'a' => (), } A -> () { 'b' => (), } },
                "duplicate parser",
            ),
            (
                quote! { A -> () { (Unknown 'a') => (), } },
                "Parser `Unknown` not found",
            ),
            (quote! { A -> () {} }, "parser must have at least one rule"),
            (
                quote! { A -> () { 'a' A => (), } },
                "has no nonrecursive base case",
            ),
            (
                quote! { A -> () { !A 'a' => (), 'b' => (), } },
                "left recursion through lookahead",
            ),
            (
                quote! {
                    A -> () { (Prefix &B) 'a' => (), 'b' => (), }
                    B -> () { A 'b' => (), 'c' => (), }
                    Prefix -> () { ' '? => (), }
                },
                "left recursion through lookahead",
            ),
        ];

        for (rules, expected) in invalid {
            let options = quote! { #[parse_it(lints = "allow")] };
            let error = grammar(options, rules)
                .compile()
                .err()
                .expect("invalid grammar");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn shadowed_alternatives_can_warn_be_denied_or_be_allowed() {
        let rules = quote! {
            A -> () { 'x' => (), "x" 'y' => (), }
            B -> () { [@'a' | @'a' 'b'] => (), }
        };
        let warning = grammar(TokenStream::new(), rules.clone())
            .compile()
            .expect("warnings should still generate a parser")
            .lint_warnings
            .to_string();
        assert_eq!(
            warning.matches("unreachable grammar alternative").count(),
            2
        );

        let deny = quote! { #[parse_it(lints = "deny")] };
        let error = grammar(deny, rules.clone())
            .compile()
            .err()
            .expect("denied lints should stop code generation")
            .to_string();
        assert_eq!(error.matches("unreachable grammar alternative").count(), 2);

        let allow = quote! { #[parse_it(lints = "allow")] };
        let middle = grammar(allow, rules)
            .compile()
            .expect("allowed lints should generate a parser");
        assert!(middle.lint_warnings.is_empty());
    }

    #[test]
    fn fragment_errors_report_the_authored_rule_location() {
        let error = grammar(
            TokenStream::new(),
            quote! {
                include!("tests/fixtures/unknown-rule.pit");
            },
        )
        .compile()
        .err()
        .expect("missing referenced rule")
        .to_string();
        assert!(
            error.contains("tests/fixtures/unknown-rule.pit:3:9"),
            "{error}"
        );
        assert!(error.contains("Parser `Missing` not found"), "{error}");
    }

    #[test]
    fn core_facts_find_a_nullable_repeat_through_nonterminals() {
        let rules = quote! {
            pub Items -> () { Empty* => (), }
            Empty -> () { Optional => (), }
            Optional -> () { 'a'? => (), }
        };
        let error = grammar(quote! { #[allow(unused_rule)] }, rules)
            .compile()
            .err()
            .expect("the repeat can stall at EOF");
        assert!(error.to_string().contains("without consuming tokens"));
    }

    #[test]
    fn named_lint_overrides_apply_to_modules_and_rules() {
        let rules = quote! {
            pub Entry -> () { unused:@'x' => (), }
            #[allow(unused_rule)]
            Private -> () { 'b' => (), }
        };
        let error = grammar(
            quote! { #[deny(unused_capture, unused_rule)] },
            rules.clone(),
        )
        .compile()
        .err()
        .expect("the unused capture is a denied lint");
        assert!(error.to_string().contains("capture `unused` is unused"));
        assert!(!error
            .to_string()
            .contains("is unreachable from a public parser"));

        let result = grammar(
            quote! { #[allow(unused_capture, unused_rule, dead_code)] },
            rules,
        )
        .compile()
        .expect("the overrides suppress both lints");
        assert!(result.lint_warnings.is_empty());
        assert_eq!(result.attrs.len(), 1, "the Rust lint is retained");
    }

    #[test]
    fn an_unreachable_branch_does_not_create_a_recursion_cycle() {
        let allow = quote! { #[parse_it(lints = "allow")] };
        let rules = quote! {
            A -> () { 'a'? => (), B => (), }
            B -> () { A => (), }
        };
        assert!(grammar(allow, rules).compile().is_ok());
    }

    #[test]
    fn invalid_recovery_annotations_have_grammar_specific_messages() {
        let invalid = [
            (
                quote! { until(), with = () },
                "at least one synchronization token",
            ),
            (quote! { before(""), with = () }, "nonempty string literal"),
            (quote! { until(';') }, "missing with = expression"),
            (quote! { with = () }, "expected until(...) or before(...)"),
        ];
        for (attribute, message) in invalid {
            let error = syn::parse2::<ParseIt>(quote! {
                #[parser]
                mod grammar {
                    #[recover(#attribute)]
                    A -> () { 'a' => (), }
                }
            })
            .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }
}
