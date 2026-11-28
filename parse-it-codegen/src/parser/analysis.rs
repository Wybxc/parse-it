use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;

use crate::{
    hash::{HashMap, HashSet},
    syntax::{Atom, Library, LintLevel, Parser, ParserMod, Production},
};

use super::frontend::literal_bound;

struct LeftCall {
    name: syn::Ident,
    in_lookahead: bool,
}

impl ParserMod {
    pub(super) fn left_recursive_rules(&self) -> Result<HashSet<syn::Ident>, TokenStream> {
        let productive = fixed_point(
            &self.parsers,
            self.externals
                .iter()
                .map(|rule| rule.name.clone())
                .collect(),
            Production::can_match,
        );
        let nullable = fixed_point(
            &self.parsers,
            self.externals
                .iter()
                .filter(|rule| !rule.consumes)
                .map(|rule| rule.name.clone())
                .collect(),
            Production::can_match_empty,
        );
        let mut direct = HashSet::default();
        let mut graph = HashMap::default();

        for parser in &self.parsers {
            let mut calls = Vec::new();
            collect_left_calls(
                parser
                    .rules
                    .iter()
                    .map(|rule| (&rule.production, rule.predicate.is_none() && !rule.fallible)),
                &nullable,
                false,
                &mut calls,
            );
            for call in calls.iter().filter(|call| call.name == parser.name) {
                if call.in_lookahead {
                    return Err(syn::Error::new(
                        call.name.span(),
                        "left recursion through lookahead is not supported",
                    )
                    .to_compile_error());
                }
                direct.insert(parser.name.clone());
            }
            graph.insert(parser.name.clone(), calls);
        }

        let mut path = Vec::new();
        let mut visited = HashSet::default();
        for parser in &self.parsers {
            if let Some(error) = indirect_cycle(&parser.name, &graph, &mut path, &mut visited) {
                return Err(error.to_compile_error());
            }
        }

        if let Some(parser) = self
            .parsers
            .iter()
            .find(|parser| !productive.contains(&parser.name))
        {
            return Err(syn::Error::new(
                parser.name.span(),
                format!("parser `{}` has no nonrecursive base case", parser.name),
            )
            .to_compile_error());
        }

        Ok(direct)
    }

    pub(super) fn lint_alternatives(&self) -> Result<TokenStream, TokenStream> {
        const MESSAGE: &str = "unreachable grammar alternative is shadowed by an earlier one";
        let mut diagnostics = TokenStream::new();
        if matches!(self.config.lints, LintLevel::Allow) {
            return Ok(diagnostics);
        }

        for parser in &self.parsers {
            inspect_alternatives(
                parser
                    .rules
                    .iter()
                    .map(|rule| (&rule.production, rule.predicate.is_none() && !rule.fallible)),
                &mut |span| {
                    let diagnostic = match self.config.lints {
                        LintLevel::Allow => unreachable!(),
                        LintLevel::Warn => quote_spanned! { span =>
                            const _: () = {
                                #[deprecated(note = #MESSAGE)]
                                const SHADOWED_GRAMMAR_ALTERNATIVE: () = ();
                                SHADOWED_GRAMMAR_ALTERNATIVE
                            };
                        },
                        LintLevel::Deny => syn::Error::new(span, MESSAGE).to_compile_error(),
                    };
                    diagnostics.extend(diagnostic);
                },
            );
        }

        if matches!(self.config.lints, LintLevel::Deny) && !diagnostics.is_empty() {
            Err(diagnostics)
        } else {
            Ok(diagnostics)
        }
    }
}

fn fixed_point(
    parsers: &[Parser],
    mut known: HashSet<syn::Ident>,
    accepts: impl Fn(&Production, &HashSet<syn::Ident>) -> bool,
) -> HashSet<syn::Ident> {
    loop {
        let previous_len = known.len();
        for parser in parsers {
            if parser
                .rules
                .iter()
                .any(|rule| accepts(&rule.production, &known))
            {
                known.insert(parser.name.clone());
            }
        }
        if known.len() == previous_len {
            return known;
        }
    }
}

fn indirect_cycle<'a>(
    name: &'a syn::Ident,
    graph: &'a HashMap<syn::Ident, Vec<LeftCall>>,
    path: &mut Vec<&'a syn::Ident>,
    visited: &mut HashSet<&'a syn::Ident>,
) -> Option<syn::Error> {
    if !visited.insert(name) {
        return None;
    }
    path.push(name);
    for call in graph.get(name).into_iter().flatten() {
        if &call.name == name {
            continue;
        }
        if let Some(start) = path.iter().position(|entry| *entry == &call.name) {
            let cycle = path[start..]
                .iter()
                .copied()
                .chain(std::iter::once(&call.name))
                .map(syn::Ident::to_string)
                .collect::<Vec<_>>()
                .join(" -> ");
            return Some(syn::Error::new(
                call.name.span(),
                format!("indirect left recursion is not supported ({cycle})"),
            ));
        }
        if let Some(error) = indirect_cycle(&call.name, graph, path, visited) {
            return Some(error);
        }
    }
    path.pop();
    None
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
    fn can_match(&self, productive: &HashSet<syn::Ident>) -> bool {
        self.parts().all(|part| part.part.can_match(productive))
    }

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
    fn can_match(&self, productive: &HashSet<syn::Ident>) -> bool {
        match self {
            Self::Library(library, args, _) => match library {
                Library::Separated { required, .. } => !required || args[0].can_match(productive),
                Library::ManyUntil => args[1].can_match(productive),
                _ => args.iter().all(|body| body.can_match(productive)),
            },
            Self::NonTerminal(name) | Self::ValueCall(name, _) => productive.contains(name),
            Self::Sub(production) | Self::SpanCapture(production, ..) => {
                production.can_match(productive)
            }
            Self::Choice(first, rest) => {
                first.can_match(productive) || rest.iter().any(|p| p.can_match(productive))
            }
            Self::Repeat1(atom) | Self::LookAhead(atom) => atom.can_match(productive),
            Self::Bounded(atom, min, _) => {
                literal_bound(min).unwrap_or(0) == 0 || atom.can_match(productive)
            }
            _ => true,
        }
    }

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
            (Self::Expect(a), Self::Expect(b)) => a == b,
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
                    A -> () { (Prefix B) 'a' => (), 'b' => (), }
                    B -> () { A 'b' => (), 'c' => (), }
                    Prefix -> () { ' '? => (), }
                },
                "A -> B -> A",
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
