use proc_macro2::TokenStream;
use quote::quote_spanned;

use crate::{
    hash::HashSet,
    syntax::{LintLevel, ParserMod},
};

use super::{
    core::{Kind, RuleId},
    summary::{Analysis, Approximation, LeftCall},
};

pub(super) struct RecursionAnalysis {
    pub(super) recursive: HashSet<RuleId>,
    pub(super) groups: Vec<Vec<RuleId>>,
}

impl ParserMod {
    pub(super) fn left_recursive_rules(
        &self,
        analysis: &Analysis<'_>,
    ) -> Result<RecursionAnalysis, TokenStream> {
        let graph: Vec<_> = analysis
            .rules()
            .iter()
            .map(|rule| analysis.left_calls(rule))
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
                for call in &graph[member.0] {
                    if owners[member.0] == owners[call.target.0] {
                        if call.in_lookahead {
                            return Err(syn::Error::new(
                                call.span,
                                "left recursion through lookahead is not supported",
                            )
                            .to_compile_error());
                        }
                        recursive.insert(member);
                    }
                }
            }
            if recursive.contains(&component[0]) {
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
                format!(
                    "parser `{}` has no nonrecursive base case",
                    parser.display_name().value()
                ),
            )));
        }

        Ok(RecursionAnalysis { recursive, groups })
    }

    pub(super) fn lint_grammar(&self, analysis: &Analysis<'_>) -> Result<TokenStream, TokenStream> {
        let rules = analysis.rules();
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
                rules[index].walk(&mut |node| {
                    let Kind::Choice { branches, .. } = &node.kind else {
                        return;
                    };
                    for (i, branch) in branches.iter().enumerate() {
                        if analysis.shadowed(&branches[..i], branch) {
                            let span = match &branch.kind {
                                Kind::Construct(action) => action.body.span,
                                _ => branch.span,
                            };
                            report(
                                shadowing,
                                span,
                                "shadowed_alternative",
                                "unreachable grammar alternative is shadowed by an earlier one",
                            );
                        }
                    }
                });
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
                    let (aggregate, mut uses) = action.capture_reads();
                    if aggregate {
                        return;
                    }
                    action
                        .body
                        .walk(&mut |node| node.own_runtime_references(&mut uses));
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
    graph: &'a [Vec<LeftCall>],
    positions: Vec<Option<usize>>,
    low: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<RuleId>,
    next: usize,
    groups: Vec<Vec<RuleId>>,
}

impl<'a> Components<'a> {
    fn of(graph: &'a [Vec<LeftCall>]) -> Vec<Vec<RuleId>> {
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

        for call in &self.graph[index] {
            let target = call.target;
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

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    use crate::syntax::{Mod, ParseIt};

    use crate::parser::core::Grammar;

    fn compile(options: TokenStream, rules: TokenStream) -> Result<Grammar, TokenStream> {
        let input: ParseIt = syn::parse2(quote! {
            #[parser]
            #options
            mod grammar { #rules }
        })
        .map_err(syn::Error::into_compile_error)?;
        let Some(Mod::Parser(grammar)) = input.mods.into_iter().next() else {
            panic!("expected a parser module");
        };
        grammar.compile()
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
            let error = compile(options, rules).err().expect("invalid grammar");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn shadowed_alternatives_can_warn_be_denied_or_be_allowed() {
        let rules = quote! {
            A -> () { 'x' => (), "x" 'y' => (), }
            B -> () { [@'a' | @'a' 'b'] => (), }
        };
        let warning = compile(TokenStream::new(), rules.clone())
            .expect("warnings should still generate a parser")
            .lint_warnings
            .to_string();
        assert_eq!(
            warning.matches("unreachable grammar alternative").count(),
            2
        );

        let deny = quote! { #[parse_it(lints = "deny")] };
        let error = compile(deny, rules.clone())
            .err()
            .expect("denied lints should stop code generation")
            .to_string();
        assert_eq!(error.matches("unreachable grammar alternative").count(), 2);

        let allow = quote! { #[parse_it(lints = "allow")] };
        let middle = compile(allow, rules).expect("allowed lints should generate a parser");
        assert!(middle.lint_warnings.is_empty());
    }

    #[test]
    fn fragment_errors_report_the_authored_rule_location() {
        let error = compile(
            TokenStream::new(),
            quote! {
                include!("tests/fixtures/unknown-rule.pit");
            },
        )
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
        let error = compile(quote! { #[allow(unused_rule)] }, rules)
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
        let error = compile(
            quote! { #[deny(unused_capture, unused_rule)] },
            rules.clone(),
        )
        .err()
        .expect("the unused capture is a denied lint");
        assert!(error.to_string().contains("capture `unused` is unused"));
        assert!(!error
            .to_string()
            .contains("is unreachable from a public parser"));

        let result = compile(
            quote! { #[allow(unused_capture, unused_rule, dead_code)] },
            rules,
        )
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
        assert!(compile(allow, rules).is_ok());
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
