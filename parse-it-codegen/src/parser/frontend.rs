use std::rc::Rc;

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{spanned::Spanned, visit_mut::VisitMut};

use crate::{
    hash::HashSet,
    parser::middle::{Capture, Control, Middle, ParserImpl, Parsing},
    syntax::{Atom, Parser, ParserMod, Part, Production, Rule},
    utils::RewriteSelfVisitor,
};

#[derive(Default)]
struct Context {
    pub parse_macros: Rc<Vec<syn::Path>>,
    pub left_recursion: HashSet<syn::Ident>,
}

impl ParserMod {
    pub fn compile(self) -> Result<Middle, TokenStream> {
        let mut ctx = Context {
            parse_macros: self.config.parse_macros.clone(),
            ..Default::default()
        };

        self.check_missing_items()?;
        let lint_warnings = self.lint_alternatives()?;
        ctx.left_recursion = self.left_recursive_rules()?;

        let crate_name = match &self.config.crate_name {
            Some(crate_name) => quote! { #crate_name },
            None => quote! { ::parse_it },
        };

        let mut parsers = Vec::with_capacity(self.parsers.len());
        for parser in self.parsers {
            let parser = parser.compile(&mut ctx)?;
            parsers.push(parser);
        }

        let middle = Middle {
            attrs: self.attrs,
            crate_name,
            mod_name: self.mod_name,
            items: self.items,
            parsers,
            lint_warnings,
            debug: self.config.debug,
        };
        Ok(middle)
    }

    fn check_missing_items(&self) -> Result<(), TokenStream> {
        let mut parsers = HashSet::default();
        for parser in &self.parsers {
            if !parsers.insert(parser.name.clone()) {
                return Err(syn::Error::new(
                    parser.name.span(),
                    format!("duplicate parser `{}`", parser.name),
                )
                .to_compile_error());
            }
            if parser.rules.is_empty() {
                return Err(syn::Error::new(
                    parser.name.span(),
                    "parser must have at least one rule",
                )
                .to_compile_error());
            }
        }
        for parser in &self.parsers {
            let mut calls = Vec::new();
            for rule in &parser.rules {
                rule.production.collect_calls(&mut calls);
            }
            for called in calls {
                if !parsers.contains(called) {
                    let message = format!("Parser `{called}` not found");
                    return Err(quote_spanned! { called.span() => compile_error!(#message); });
                }
            }
        }
        Ok(())
    }
}

impl Parser {
    fn compile(self, ctx: &mut Context) -> Result<ParserImpl, TokenStream> {
        let parser = Parsing::choice_nocap(
            self.rules.into_iter().map(|rule| rule.compile(ctx)),
            self.name.span(),
        )?;

        let left_recursive = ctx.left_recursion.contains(&self.name);
        Ok(ParserImpl {
            name: self.name,
            parser,
            left_recursive,
            recovery: self.recovery,
            vis: self.vis,
            ret_ty: self.ty,
        })
    }
}

impl Rule {
    fn compile(mut self, ctx: &mut Context) -> Result<Parsing, TokenStream> {
        let span = self.action.span();
        let mut parser = self.production.compile(ctx, span)?;

        let mut visitor = RewriteSelfVisitor::new(ctx.parse_macros.clone());
        visitor.visit_expr_mut(&mut self.action);
        if visitor.referred_self {
            parser.capture = Capture::Named(
                Box::new(syn::Pat::Ident(syn::PatIdent {
                    attrs: Vec::new(),
                    by_ref: None,
                    mutability: None,
                    ident: visitor.self_ident,
                    subpat: None,
                })),
                Box::new(parser.capture),
            );
        }

        Ok(parser.map(self.action))
    }
}

impl Production {
    fn compile(self, ctx: &mut Context, span: Span) -> Result<Parsing, TokenStream> {
        let mut result = self.parts.0.compile(ctx, span)?;
        for part in self.parts.1 {
            let part = part.compile(ctx, span)?;
            result = result.then(Box::new(part));
        }
        Ok(result)
    }

    fn collect_calls<'a>(&'a self, calls: &mut Vec<&'a syn::Ident>) {
        for part in self.parts() {
            part.part.collect_calls(calls);
        }
    }

    fn may_progress(&self) -> bool {
        self.parts().any(|part| part.part.may_progress())
    }

    pub(super) fn is_infallible(&self) -> bool {
        self.parts().all(|part| part.part.is_infallible())
    }
}

impl Part {
    fn compile(self, ctx: &mut Context, span: Span) -> Result<Parsing, TokenStream> {
        let mut parser = self.part.compile(ctx, span)?;
        match self.capture {
            crate::syntax::Capture::Named(name) => {
                parser.capture = Capture::Named(name, Box::new(parser.capture));
            }
            crate::syntax::Capture::Loud => {
                if !parser.capture.is_loud() {
                    parser.capture = Capture::Loud;
                }
            }
            crate::syntax::Capture::NotSpecified => {}
        }
        Ok(parser)
    }
}

impl Atom {
    fn compile(self, ctx: &mut Context, span: Span) -> Result<Parsing, TokenStream> {
        match self {
            Atom::Empty(_) => Ok(Parsing::control(Control::Empty, span)),
            Atom::End(_) => Ok(Parsing::control(Control::End, span)),
            Atom::Cut(_) => Ok(Parsing::control(Control::Cut, span)),
            Atom::Terminal(lit) => Ok(Parsing::just(lit, span)),
            Atom::PatTerminal(pat) => Ok(Parsing::just_pat(pat, span)),
            Atom::TypePterminal(ty) => Ok(Parsing::just_type(ty, span)),
            Atom::NonTerminal(name) => Ok(Parsing::call(name, span)),
            Atom::Sub(p) => p.compile(ctx, span),
            Atom::Choice(first, rest) => first
                .compile(ctx, span)?
                .choice(rest.into_iter().map(|p| p.compile(ctx, span))),
            Atom::Repeat(p) => p.compile_repetition(ctx, span, 0),
            Atom::Repeat1(p) => p.compile_repetition(ctx, span, 1),
            Atom::Optional(p) => Ok(p.compile(ctx, span)?.optional()),
            Atom::LookAhead(p) => Ok(p.compile(ctx, span)?.look_ahead()),
            Atom::LookAheadNot(p) => Ok(p.compile(ctx, span)?.look_ahead_not()),
        }
    }

    fn compile_repetition(
        self,
        ctx: &mut Context,
        span: Span,
        at_least: usize,
    ) -> Result<Parsing, TokenStream> {
        let message = if self.is_infallible() {
            "a repeated expression must be able to fail"
        } else if !self.may_progress() {
            "a repeated expression must be able to consume input"
        } else {
            return Ok(self.compile(ctx, span)?.repeat(at_least));
        };
        Err(syn::Error::new(self.first_token_span(), message).to_compile_error())
    }

    // Prove only local cases. A called rule or an input-dependent choice may
    // still succeed at the same byte offset, so repetitions also check progress
    // at runtime.
    fn is_infallible(&self) -> bool {
        match self {
            Atom::Empty(_) | Atom::Cut(_) | Atom::Repeat(_) | Atom::Optional(_) => true,
            Atom::Sub(p) => p.is_infallible(),
            Atom::Choice(first, rest) => {
                first.is_infallible() || rest.iter().any(Production::is_infallible)
            }
            _ => false,
        }
    }

    pub(super) fn first_token_span(&self) -> Span {
        match self {
            Atom::Empty(span) | Atom::End(span) | Atom::Cut(span) => *span,
            Atom::Terminal(lit) => lit.span(),
            Atom::PatTerminal(pat) => pat.span(),
            Atom::TypePterminal(ty) => ty.span(),
            Atom::NonTerminal(name) => name.span(),
            Atom::Sub(p) | Atom::Choice(p, _) => p.parts.0.part.first_token_span(),
            Atom::Repeat(p)
            | Atom::Repeat1(p)
            | Atom::Optional(p)
            | Atom::LookAhead(p)
            | Atom::LookAheadNot(p) => p.first_token_span(),
        }
    }

    fn collect_calls<'a>(&'a self, calls: &mut Vec<&'a syn::Ident>) {
        match self {
            Atom::NonTerminal(name) => calls.push(name),
            Atom::Sub(production) => production.collect_calls(calls),
            Atom::Choice(first, rest) => {
                first.collect_calls(calls);
                for production in rest {
                    production.collect_calls(calls);
                }
            }
            Atom::Repeat(atom)
            | Atom::Repeat1(atom)
            | Atom::Optional(atom)
            | Atom::LookAhead(atom)
            | Atom::LookAheadNot(atom) => atom.collect_calls(calls),
            _ => {}
        }
    }

    /// Whether this atom may make progress when parsing.
    fn may_progress(&self) -> bool {
        match self {
            Atom::Terminal(_)
            | Atom::PatTerminal(_)
            | Atom::TypePterminal(_)
            | Atom::NonTerminal(_) => true,
            Atom::Empty(_)
            | Atom::End(_)
            | Atom::Cut(_)
            | Atom::LookAhead(_)
            | Atom::LookAheadNot(_) => false,
            Atom::Sub(p) => p.may_progress(),
            Atom::Choice(first, rest) => {
                first.may_progress() || rest.iter().any(|p| p.may_progress())
            }
            Atom::Repeat(p) | Atom::Repeat1(p) | Atom::Optional(p) => p.may_progress(),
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
