use std::{rc::Rc, vec};

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{spanned::Spanned, visit_mut::VisitMut};

use crate::{
    hash::{HashMap, HashSet, OrderedMap, OrderedSet},
    parser::middle::{Capture, MemoKind, Middle, ParserImpl, ParserRef, Parsing},
    syntax::{Atom, Parser, ParserMod, Part, Production, Rule},
    utils::RewriteSelfVisitor,
};

#[derive(Default)]
struct Context {
    pub parse_macros: Rc<Vec<syn::Path>>,
    pub left_calls: HashMap<syn::Ident, HashSet<syn::Ident>>,
    pub left_recursion: HashSet<syn::Ident>,
    pub direct_depends: HashMap<syn::Ident, OrderedMap<syn::Ident, ParserRef>>,
    pub depends: HashMap<syn::Ident, OrderedMap<syn::Ident, ParserRef>>,
}

impl ParserMod {
    pub fn compile(self) -> Result<Middle, TokenStream> {
        let mut ctx = Context {
            parse_macros: self.config.parse_macros.clone(),
            ..Default::default()
        };

        self.check_missing_items(&mut ctx)?;
        self.analyze_left_recursion(&mut ctx);
        self.analyze_depends(&mut ctx);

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
            debug: self.config.debug,
        };
        Ok(middle)
    }

    fn check_missing_items(&self, ctx: &mut Context) -> Result<(), TokenStream> {
        let parsers = self
            .parsers
            .iter()
            .map(|p| p.name.clone())
            .collect::<HashSet<_>>();
        for parser in &self.parsers {
            for depend in parser.analyze_direct_depends(ctx).keys() {
                if !parsers.contains(depend) {
                    let e = format!("Parser `{depend}` not found");
                    return Err(quote_spanned! { depend.span() => compile_error!(#e); });
                }
            }
        }
        Ok(())
    }

    fn analyze_left_recursion(&self, ctx: &mut Context) {
        for parser in &self.parsers {
            parser.analyze_left_calls(ctx);
        }

        // left recursion is a FVS in the left_calls graph
        for name in ctx.left_calls.keys() {
            if ctx.left_recursion.contains(name) {
                continue;
            }
            let mut stack = OrderedSet::default();
            stack.insert(name);
            while let Some(name) = stack.pop_back() {
                for dep in &ctx.left_calls[name] {
                    if ctx.left_recursion.contains(dep) {
                        continue;
                    }
                    if !stack.insert(dep) || dep == name {
                        ctx.left_recursion.insert(name.clone());
                        break;
                    }
                }
            }
        }
    }

    fn analyze_depends(&self, ctx: &mut Context) {
        for parser in &self.parsers {
            parser.analyze_direct_depends(ctx);
        }

        // full dependencies are transitive closure of direct dependencies
        for name in ctx.direct_depends.keys() {
            let mut depends = OrderedMap::default();
            let mut stack = vec![name];
            while let Some(name) = stack.pop() {
                if depends.contains_key(name) {
                    continue;
                }
                depends.insert(name.clone(), ParserRef::new(name));
                stack.extend(ctx.direct_depends[name].keys());
            }
            depends.remove(name);
            ctx.depends.insert(name.clone(), depends);
        }
    }
}

impl Parser {
    fn compile(self, ctx: &mut Context) -> Result<ParserImpl, TokenStream> {
        let curr = ParserRef::new(&self.name);
        let depends = ctx.depends[&self.name]
            .iter()
            .map(|(p, i)| (i.clone(), p.clone()))
            .collect();
        if self.rules.is_empty() {
            return Err(
                quote_spanned! { self.name.span() => compile_error!("parser must have at least one rule"); },
            );
        }
        let parser = Parsing::choice_nocap(
            self.rules.into_iter().map(|rule| rule.compile(ctx)),
            self.name.span(),
        )?;

        let memo = if ctx.left_recursion.contains(&self.name) {
            MemoKind::LeftRec
        } else {
            MemoKind::Memorize
        };

        Ok(ParserImpl {
            name: self.name,
            curr,
            parser,
            memo,
            vis: self.vis,
            ret_ty: self.ty,
            depends,
        })
    }

    fn analyze_left_calls<'a>(&self, ctx: &'a mut Context) -> &'a HashSet<syn::Ident> {
        ctx.left_calls
            .entry(self.name.clone())
            .or_insert_with(move || {
                let mut set = HashSet::default();
                for rule in &self.rules {
                    set.extend(rule.left_calls());
                }
                set
            })
    }

    fn analyze_direct_depends<'a>(
        &self,
        ctx: &'a mut Context,
    ) -> &'a OrderedMap<syn::Ident, ParserRef> {
        ctx.direct_depends
            .entry(self.name.clone())
            .or_insert_with(move || {
                let mut depends = OrderedMap::default();
                for rule in &self.rules {
                    rule.production
                        .analyze_direct_depends(&mut depends, &self.name);
                }
                depends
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

    fn left_calls(&self) -> impl Iterator<Item = syn::Ident> + '_ {
        self.production
            .first_progress()
            .filter_map(|part| match &part.part {
                Atom::NonTerminal(p) => Some(p.clone()),
                _ => None,
            })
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

    /// Iterate over the parts that may "make first progress" when parsing.
    fn first_progress(&self) -> impl Iterator<Item = &Part> {
        let mut iter = self.parts();
        let mut finished = false;
        std::iter::from_fn(move || {
            if finished {
                return None;
            }
            for part in iter.by_ref() {
                if part.part.must_progress() {
                    finished = true;
                    return Some(part);
                } else if part.part.may_progress() {
                    return Some(part);
                }
            }
            finished = true;
            None
        })
    }

    fn analyze_direct_depends(
        &self,
        depends: &mut OrderedMap<syn::Ident, ParserRef>,
        curr: &syn::Ident,
    ) {
        for part in self.parts() {
            part.part.analyze_direct_depends(depends, curr);
        }
    }

    /// Whether this production must make progress when parsing.
    fn must_progress(&self) -> bool {
        self.first_progress().any(|p| p.part.must_progress())
    }

    /// Whether this production may make progress when parsing.
    fn may_progress(&self) -> bool {
        self.first_progress().any(|p| p.part.may_progress())
    }

    fn is_infallible(&self) -> bool {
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
            Atom::Terminal(lit) => Ok(Parsing::just(lit, span)),
            Atom::PatTerminal(pat) => Ok(Parsing::just_pat(pat, span)),
            Atom::TypePterminal(ty) => Ok(Parsing::just_type(ty, span)),
            Atom::NonTerminal(name) => {
                let depends = ctx.depends.get(&name).ok_or_else(|| {
                    quote_spanned! { name.span() => compile_error!("use of undeclared parser"); }
                })?;
                let depends = depends.iter().map(|(_, p)| p.clone()).collect();
                Ok(Parsing::call(name, depends, span))
            }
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
            Atom::Repeat(_) | Atom::Optional(_) => true,
            Atom::Sub(p) => p.is_infallible(),
            Atom::Choice(first, rest) => {
                first.is_infallible() || rest.iter().any(Production::is_infallible)
            }
            _ => false,
        }
    }

    fn first_token_span(&self) -> Span {
        match self {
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

    fn analyze_direct_depends(
        &self,
        depends: &mut OrderedMap<syn::Ident, ParserRef>,
        curr: &syn::Ident,
    ) {
        match self {
            Atom::NonTerminal(name) if name != curr => {
                depends.insert(name.clone(), ParserRef::new(name));
            }
            Atom::Sub(p) => p.analyze_direct_depends(depends, curr),
            Atom::Choice(first, rest) => {
                first.analyze_direct_depends(depends, curr);
                for p in rest {
                    p.analyze_direct_depends(depends, curr);
                }
            }
            Atom::Repeat(p)
            | Atom::Repeat1(p)
            | Atom::Optional(p)
            | Atom::LookAhead(p)
            | Atom::LookAheadNot(p) => p.analyze_direct_depends(depends, curr),
            _ => {}
        }
    }

    /// Whether this atom must make progress when parsing.
    fn must_progress(&self) -> bool {
        match self {
            Atom::Terminal(_)
            | Atom::PatTerminal(_)
            | Atom::TypePterminal(_)
            | Atom::NonTerminal(_) => true,
            Atom::Repeat(_) | Atom::Optional(_) | Atom::LookAhead(_) | Atom::LookAheadNot(_) => {
                false
            }
            Atom::Sub(p) => p.must_progress(),
            Atom::Choice(first, rest) => {
                first.must_progress() && rest.iter().all(|p| p.must_progress())
            }
            Atom::Repeat1(p) => p.must_progress(),
        }
    }

    /// Whether this atom may make progress when parsing.
    fn may_progress(&self) -> bool {
        match self {
            Atom::Terminal(_)
            | Atom::PatTerminal(_)
            | Atom::TypePterminal(_)
            | Atom::NonTerminal(_) => true,
            Atom::LookAhead(_) | Atom::LookAheadNot(_) => false,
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
