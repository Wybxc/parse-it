//! Instantiate grammar templates before loading any analysis tables.

use std::fmt::Write as _;

use proc_macro2::Span;
use quote::{format_ident, ToTokens};
use syn::{parse_quote, visit_mut::VisitMut};

use crate::{
    hash::{HashMap, HashSet},
    syntax::{Atom, Capture, Library, Parser, ParserMod, Production, Rule, Template},
};

pub(super) fn instantiate(module: &mut ParserMod) -> syn::Result<()> {
    if module
        .parsers
        .iter()
        .all(|rule| rule.template.is_none() && !matches!(rule.ty, syn::Type::Infer(_)))
    {
        return Ok(());
    }

    let runtime = if module.modules.is_empty() {
        module
            .config
            .crate_name
            .as_ref()
            .map_or_else(|| quote::quote!(::parse_it), |name| quote::quote!(#name))
    } else {
        let alias = super::backend::runtime_alias();
        quote::quote!(#alias)
    };
    let mut engine = Engine {
        runtime,
        ..Engine::default()
    };
    for external in &module.externals {
        engine.names.insert(external.name.clone());
        engine.externals.insert(external.name.clone());
        if let Some(output) = &external.output {
            engine.outputs.insert(external.name.clone(), output.clone());
        }
    }

    let mut declarations = Vec::new();
    for parser in std::mem::take(&mut module.parsers) {
        engine.scopes.insert(parser.name.clone(), parser.scope);
        if !engine.names.insert(parser.name.clone()) {
            return Err(syn::Error::new(
                parser.name.span(),
                format!("duplicate parser `{}`", parser.name),
            ));
        }
        if parser.template.is_some() {
            engine.templates.insert(parser.name.clone(), parser);
        } else {
            if matches!(parser.ty, syn::Type::Infer(_)) {
                engine
                    .pending_outputs
                    .insert(parser.name.clone(), parser.clone());
            } else {
                engine
                    .outputs
                    .insert(parser.name.clone(), parser.ty.clone());
            }
            declarations.push(parser);
        }
    }
    for parser in &mut declarations {
        if matches!(parser.ty, syn::Type::Infer(_)) {
            parser.ty = engine
                .inferred_output(&parser.name)
                .ok_or_else(|| parser.contextualize(inference_error(parser.name.span())))?;
        }
        engine.expand_rule(parser)?;
    }
    declarations.extend(engine.generated);
    module.parsers = declarations;
    Ok(())
}

#[derive(Default)]
struct Engine {
    runtime: proc_macro2::TokenStream,
    templates: HashMap<syn::Ident, Parser>,
    outputs: HashMap<syn::Ident, syn::Type>,
    scopes: HashMap<syn::Ident, usize>,
    pending_outputs: HashMap<syn::Ident, Parser>,
    argument_origins: HashMap<syn::Ident, Production>,
    instances: HashMap<Key, syn::Ident>,
    generated: Vec<Parser>,
    names: HashSet<syn::Ident>,
    externals: HashSet<syn::Ident>,
    next_number: usize,
    depth: usize,
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    name: syn::Ident,
    types: Vec<String>,
    arguments: Vec<String>,
}

impl Engine {
    fn new_name(&mut self, span: Span) -> syn::Ident {
        loop {
            let number = self.next_number;
            self.next_number += 1;
            let name = format_ident!(
                "__ParseItInstance{}",
                number,
                span = span.resolved_at(Span::mixed_site())
            );
            if self.names.insert(name.clone()) {
                return name;
            }
        }
    }

    fn expand_rule(&mut self, parser: &mut Parser) -> syn::Result<()> {
        for rule in &mut parser.rules {
            self.expand_production(&mut rule.production, parser.scope)?;
        }
        Ok(())
    }

    fn expand_production(&mut self, production: &mut Production, scope: usize) -> syn::Result<()> {
        for part in parts_mut(production) {
            self.expand_atom(&mut part.part, scope)?;
        }
        Ok(())
    }

    fn expand_atom(&mut self, atom: &mut Atom, scope: usize) -> syn::Result<()> {
        if let Atom::TemplateCall(name, explicit, arguments) = atom {
            for argument in arguments.iter_mut() {
                self.expand_production(argument, scope)?;
            }
            *atom = Atom::NonTerminal(self.resolve(name, explicit, arguments, scope)?);
            return Ok(());
        }
        match atom {
            Atom::Sub(body) | Atom::SpanCapture(body, ..) => self.expand_production(body, scope),
            Atom::Choice(first, rest) => {
                self.expand_production(first, scope)?;
                rest.iter_mut()
                    .try_for_each(|body| self.expand_production(body, scope))
            }
            Atom::Library(_, args, _) => args
                .iter_mut()
                .try_for_each(|body| self.expand_production(body, scope)),
            Atom::Repeat(body)
            | Atom::Repeat1(body)
            | Atom::Optional(body)
            | Atom::Bounded(body, ..)
            | Atom::LookAhead(body)
            | Atom::LookAheadNot(body) => self.expand_atom(body, scope),
            _ => Ok(()),
        }
    }

    fn resolve(
        &mut self,
        name: &syn::Ident,
        explicit: &[syn::Type],
        arguments: &[Production],
        caller_scope: usize,
    ) -> syn::Result<syn::Ident> {
        let mut parser = self
            .templates
            .get(name)
            .ok_or_else(|| syn::Error::new(name.span(), "undefined grammar template"))?
            .clone();
        let template = parser.template.take().unwrap();
        if caller_scope != parser.scope
            && (arguments
                .iter()
                .any(|argument| argument_uses_rust_scope(argument, &self.externals))
                || !explicit.is_empty())
        {
            return Err(syn::Error::new(name.span(),
                "wrap a cross-module template argument with Rust types or expressions in a named rule"));
        }
        let types = self.types(&template, explicit, arguments, name.span(), parser.scope)?;
        let key = Key {
            name: name.clone(),
            types: template
                .types
                .iter()
                .map(|name| render(&types[name]))
                .collect(),
            arguments: arguments
                .iter()
                .map(|argument| self.key(argument))
                .collect(),
        };
        if let Some(instance) = self.instances.get(&key) {
            return Ok(instance.clone());
        }
        if self.depth >= 48 || self.instances.len() >= 4096 {
            return Err(syn::Error::new(name.span(), "grammar template instantiation limit exceeded (an expanding recursive template is likely)"));
        }

        let instance = self.new_name(name.span());
        self.instances.insert(key, instance.clone());
        parser.name = instance.clone();
        parser.vis = syn::Visibility::Inherited;
        parser.entry_name = None;
        self.scopes.insert(instance.clone(), parser.scope);
        let mut substitution = Substitution {
            types: &types,
            arguments: HashMap::default(),
        };
        substitution.visit_type_mut(&mut parser.ty);
        let inferred = matches!(parser.ty, syn::Type::Infer(_));
        if !inferred {
            self.outputs.insert(instance.clone(), parser.ty.clone());
        }
        for (arg, value) in template.arguments.into_iter().zip(arguments) {
            let mut ty = arg.ty;
            substitution.visit_type_mut(&mut ty);
            let replacement = if matches!(ty, syn::Type::Infer(_)) {
                Atom::Sub(Box::new(value.clone()))
            } else {
                let helper = self.new_name(name.span());
                self.argument_origins.insert(helper.clone(), value.clone());
                self.scopes.insert(helper.clone(), parser.scope);
                let mut production = value.clone();
                if production.parts.1.is_empty()
                    && matches!(production.parts.0.part, Atom::Terminal(_))
                    && matches!(production.parts.0.capture, Capture::NotSpecified)
                {
                    production.parts.0.capture = Capture::Loud;
                }
                self.outputs.insert(helper.clone(), ty.clone());
                self.generated.push(Parser {
                    vis: syn::Visibility::Inherited,
                    name: helper.clone(),
                    parameters: Vec::new(),
                    template: None,
                    ty,
                    rules: vec![Rule {
                        production,
                        predicate: None,
                        action: parse_quote!(self),
                        fallible: false,
                    }],
                    recovery: None,
                    label: None,
                    lints: Default::default(),
                    origin: parser.origin.clone(),
                    display_name: None,
                    scope: parser.scope,
                    entry_name: None,
                });
                Atom::NonTerminal(helper)
            };
            substitution.arguments.insert(arg.name, replacement);
        }
        for rule in &mut parser.rules {
            substitution.production(&mut rule.production);
            substitution.visit_expr_mut(&mut rule.action);
            if let Some(predicate) = &mut rule.predicate {
                substitution.visit_expr_mut(predicate);
            }
        }
        if let Some(recovery) = &mut parser.recovery {
            match recovery {
                crate::syntax::Recovery::Synchronize { fallback, .. } => {
                    substitution.visit_expr_mut(fallback)
                }
                crate::syntax::Recovery::Custom(path) => substitution.visit_path_mut(path),
            }
        }
        self.depth += 1;
        let expanded = self.expand_rule(&mut parser);
        self.depth -= 1;
        expanded?;
        if inferred {
            parser.ty = self
                .forwarded_output(&parser)
                .ok_or_else(|| parser.contextualize(inference_error(name.span())))?;
            self.outputs.insert(instance.clone(), parser.ty.clone());
        }
        self.generated.push(parser);
        Ok(instance)
    }

    fn types(
        &mut self,
        template: &Template,
        explicit: &[syn::Type],
        arguments: &[Production],
        span: Span,
        scope: usize,
    ) -> syn::Result<HashMap<syn::Ident, syn::Type>> {
        let mut resolved = HashMap::default();
        if !explicit.is_empty() {
            if explicit.len() != template.types.len() {
                return Err(syn::Error::new(
                    span,
                    format!("expected {} explicit type arguments", template.types.len()),
                ));
            }
            resolved.extend(template.types.iter().cloned().zip(explicit.iter().cloned()));
        } else {
            for (parameter, argument) in template.arguments.iter().zip(arguments) {
                if let Some(ty) = self.output_of(argument, scope) {
                    infer(&parameter.ty, &ty, &template.types, &mut resolved);
                }
            }
        }
        for parameter in &template.types {
            if !resolved.contains_key(parameter) {
                let parameter = template.type_parameter_name(parameter);
                return Err(syn::Error::new(span, format!("cannot infer {parameter}; pass a typed grammar rule or explicit type arguments before ';'")));
            }
        }
        Ok(resolved)
    }

    fn inferred_output(&mut self, name: &syn::Ident) -> Option<syn::Type> {
        if let Some(output) = self.outputs.get(name) {
            return Some(output.clone());
        }
        let mut parser = self.pending_outputs.remove(name)?;
        self.expand_rule(&mut parser).ok()?;
        let output = self.forwarded_output(&parser)?;
        self.outputs.insert(name.clone(), output.clone());
        Some(output)
    }

    fn forwarded_output(&mut self, parser: &Parser) -> Option<syn::Type> {
        let mut output = None;
        for rule in &parser.rules {
            if rule.fallible
                || !matches!(&rule.action, syn::Expr::Path(path) if path.qself.is_none() && path.path.is_ident("self"))
            {
                return None;
            }
            let ty = packed_type(self.production_types(&rule.production, false, parser.scope)?);
            if output.as_ref().is_some_and(|old| old != &ty) {
                return None;
            }
            output = Some(ty);
        }
        output
    }

    fn output_of(&mut self, production: &Production, scope: usize) -> Option<syn::Type> {
        let literal = production.parts.1.is_empty()
            && matches!(production.parts.0.capture, Capture::NotSpecified)
            && matches!(production.parts.0.part, Atom::Terminal(_));
        let slots = self.production_types(production, literal, scope)?;
        Some(packed_type(slots))
    }

    fn production_types(
        &mut self,
        production: &Production,
        loud: bool,
        scope: usize,
    ) -> Option<Vec<syn::Type>> {
        let mut slots = Vec::new();
        for part in production.parts() {
            match part.capture {
                Capture::Silent => {}
                Capture::Loud => slots.extend(self.atom_types(&part.part, true, scope)?),
                Capture::NotSpecified => slots.extend(self.atom_types(&part.part, loud, scope)?),
                Capture::Named(_, explicit) => {
                    let mut value = self.atom_types(&part.part, loud || explicit, scope)?;
                    if value.is_empty() && !loud && !explicit {
                        value = self.atom_types(&part.part, true, scope)?;
                    }
                    if value.is_empty() {
                        return None;
                    }
                    slots.push(packed_type(value));
                }
            }
        }
        Some(slots)
    }

    fn atom_types(&mut self, atom: &Atom, loud: bool, scope: usize) -> Option<Vec<syn::Type>> {
        let scalar = match atom {
            Atom::Terminal(syn::Lit::Char(_)) if loud => parse_quote!(char),
            Atom::Terminal(syn::Lit::Str(_)) if loud => parse_quote!(&'src str),
            Atom::TypePterminal(ty) => ty.clone(),
            Atom::NonTerminal(name) | Atom::ValueCall(name, _) => {
                let output = self.inferred_output(name)?;
                if self.scopes.get(name).is_some_and(|origin| *origin != scope)
                    && !scope_independent(&output)
                {
                    let alias = super::backend::output_alias(name);
                    parse_quote!(#alias<'src>)
                } else {
                    output
                }
            }
            Atom::Sub(production) => return self.production_types(production, loud, scope),
            Atom::Choice(first, rest) => {
                let slots = self.production_types(first, loud, scope)?;
                for branch in rest {
                    if self.production_types(branch, loud, scope)? != slots {
                        return None;
                    }
                }
                return Some(slots);
            }
            Atom::Repeat(body)
            | Atom::Repeat1(body)
            | Atom::Bounded(body, ..)
            | Atom::Optional(body) => {
                let item = self.atom_types(body, loud, scope)?;
                if item.is_empty() {
                    return Some(item);
                }
                let output = packed_type(item);
                if matches!(atom, Atom::Optional(_)) {
                    parse_quote!(::std::option::Option<#output>)
                } else {
                    parse_quote!(::std::vec::Vec<#output>)
                }
            }
            Atom::Library(library, arguments, _) => {
                let item = match library {
                    Library::Delimited => return self.production_types(&arguments[1], loud, scope),
                    Library::Terminated => {
                        return self.production_types(&arguments[0], loud, scope)
                    }
                    Library::Separated { .. } | Library::ManyUntil => {
                        self.production_types(&arguments[0], loud, scope)?
                    }
                };
                if item.is_empty() {
                    return Some(item);
                }
                let output = packed_type(item);
                parse_quote!(::std::vec::Vec<#output>)
            }
            Atom::SpanCapture(_, true, _) => parse_quote!(&'src str),
            Atom::SpanCapture(body, false, _) => {
                let value = packed_type(self.production_types(body, loud, scope)?);
                // Resolve through the runtime facade even when the macro crate is renamed.
                let runtime = &self.runtime;
                parse_quote!(#runtime::Spanned<#value>)
            }
            Atom::Empty(_)
            | Atom::End(_)
            | Atom::Cut(_)
            | Atom::Expect(..)
            | Atom::LookAhead(_)
            | Atom::LookAheadNot(_)
            | Atom::Terminal(_) => return Some(Vec::new()),
            _ => return None,
        };
        Some(vec![scalar])
    }

    fn key(&self, production: &Production) -> String {
        if production.parts.1.is_empty()
            && matches!(production.parts.0.capture, Capture::NotSpecified)
        {
            match &production.parts.0.part {
                Atom::Sub(body) => return self.key(body),
                Atom::NonTerminal(name) if self.argument_origins.contains_key(name) => {
                    return self.key(&self.argument_origins[name])
                }
                _ => {}
            }
        }
        let mut key = String::new();
        for part in production.parts() {
            let capture = match &part.capture {
                Capture::Loud => "@".to_owned(),
                Capture::Silent => "~".to_owned(),
                Capture::NotSpecified => String::new(),
                Capture::Named(pattern, loud) => format!("{}:{loud}", render(pattern.as_ref())),
            };
            write!(key, "({capture:?},{:?})", self.atom_key(&part.part)).unwrap();
        }
        key
    }

    fn atom_key(&self, atom: &Atom) -> String {
        match atom {
            Atom::Empty(_) => "empty".into(),
            Atom::End(_) => "end".into(),
            Atom::Cut(_) => "cut".into(),
            Atom::Terminal(lit) => format!("literal {}", render(lit)),
            Atom::Expect(lit, strategy) => format!("expect {strategy:?} {}", render(lit)),
            Atom::PatTerminal(pat) => format!("pattern {}", render(pat)),
            Atom::TypePterminal(ty) => format!("type {}", render(ty)),
            Atom::NonTerminal(name) => format!("call {name}"),
            Atom::ValueCall(name, args) => format!(
                "call {name} {:?}",
                args.iter().map(render).collect::<Vec<_>>()
            ),
            Atom::TemplateCall(..) => unreachable!("arguments are resolved before keying"),
            Atom::Sub(body) => format!("group {}", self.key(body)),
            Atom::SpanCapture(body, lexeme, _) => format!("span {lexeme} {}", self.key(body)),
            Atom::Choice(first, rest) => {
                let keys = std::iter::once(first.as_ref())
                    .chain(rest)
                    .map(|body| self.key(body))
                    .collect::<Vec<_>>();
                format!("choice {keys:?}")
            }
            Atom::Library(library, args, _) => format!(
                "{library:?} {:?}",
                args.iter().map(|body| self.key(body)).collect::<Vec<_>>()
            ),
            Atom::Repeat(body) => format!("zero or more {}", self.atom_key(body)),
            Atom::Repeat1(body) => format!("one or more {}", self.atom_key(body)),
            Atom::Optional(body) => format!("optional {}", self.atom_key(body)),
            Atom::LookAhead(body) => format!("positive {}", self.atom_key(body)),
            Atom::LookAheadNot(body) => format!("negative {}", self.atom_key(body)),
            Atom::Bounded(body, min, max) => format!(
                "bounded {:?} {:?} {}",
                render(min.as_ref()),
                max.as_deref().map(render),
                self.atom_key(body)
            ),
        }
    }
}

fn scope_independent(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(path) => {
            path.path.leading_colon.is_some()
                && path
                    .path
                    .segments
                    .iter()
                    .all(|segment| segment.arguments.is_empty())
                || path.path.get_ident().is_some_and(|name| {
                    matches!(
                        name.to_string().as_str(),
                        "bool"
                            | "char"
                            | "str"
                            | "usize"
                            | "u8"
                            | "u16"
                            | "u32"
                            | "u64"
                            | "u128"
                            | "isize"
                            | "i8"
                            | "i16"
                            | "i32"
                            | "i64"
                            | "i128"
                            | "f32"
                            | "f64"
                    )
                })
        }
        syn::Type::Reference(reference) => scope_independent(&reference.elem),
        syn::Type::Tuple(tuple) => tuple.elems.iter().all(scope_independent),
        _ => false,
    }
}

fn argument_uses_rust_scope(production: &Production, externals: &HashSet<syn::Ident>) -> bool {
    fn scoped(atom: &Atom, externals: &HashSet<syn::Ident>) -> bool {
        match atom {
            Atom::PatTerminal(_)
            | Atom::TypePterminal(_)
            | Atom::ValueCall(..)
            | Atom::Bounded(..) => true,
            Atom::NonTerminal(name) => externals.contains(name),
            Atom::Sub(body) | Atom::SpanCapture(body, ..) => {
                argument_uses_rust_scope(body, externals)
            }
            Atom::Choice(first, rest) => {
                argument_uses_rust_scope(first, externals)
                    || rest
                        .iter()
                        .any(|body| argument_uses_rust_scope(body, externals))
            }
            Atom::Library(_, args, _) | Atom::TemplateCall(_, _, args) => args
                .iter()
                .any(|body| argument_uses_rust_scope(body, externals)),
            Atom::Repeat(body)
            | Atom::Repeat1(body)
            | Atom::Optional(body)
            | Atom::LookAhead(body)
            | Atom::LookAheadNot(body) => scoped(body, externals),
            _ => false,
        }
    }
    production.parts().any(|part| {
        matches!(&part.capture, Capture::Named(pattern, _) if !matches!(pattern.as_ref(), syn::Pat::Ident(_))) || scoped(&part.part, externals)
    })
}

fn inference_error(span: Span) -> syn::Error {
    syn::Error::new(
        span,
        "cannot infer this rule's output; use '-> Type' or forward one known capture shape with '=> self'",
    )
}

fn render(value: &impl ToTokens) -> String {
    value.to_token_stream().to_string()
}

fn infer(
    expected: &syn::Type,
    actual: &syn::Type,
    generics: &[syn::Ident],
    resolved: &mut HashMap<syn::Ident, syn::Type>,
) {
    match (expected, actual) {
        (syn::Type::Tuple(a), syn::Type::Tuple(b)) if a.elems.len() == b.elems.len() => {
            for (a, b) in a.elems.iter().zip(&b.elems) {
                infer(a, b, generics, resolved);
            }
            return;
        }
        (syn::Type::Reference(a), syn::Type::Reference(b)) if a.mutability == b.mutability => {
            infer(&a.elem, &b.elem, generics, resolved);
            return;
        }
        _ => {}
    }
    if let syn::Type::Path(syn::TypePath { qself: None, path }) = expected {
        if let Some(name) = path.get_ident().filter(|name| generics.contains(name)) {
            resolved
                .entry(name.clone())
                .or_insert_with(|| actual.clone());
            return;
        }
        if let syn::Type::Path(syn::TypePath {
            qself: None,
            path: actual_path,
        }) = actual
        {
            if let (Some(expected), Some(actual)) =
                (path.segments.last(), actual_path.segments.last())
            {
                if expected.ident == actual.ident {
                    if let (
                        syn::PathArguments::AngleBracketed(a),
                        syn::PathArguments::AngleBracketed(b),
                    ) = (&expected.arguments, &actual.arguments)
                    {
                        for (a, b) in a.args.iter().zip(&b.args) {
                            if let (syn::GenericArgument::Type(a), syn::GenericArgument::Type(b)) =
                                (a, b)
                            {
                                infer(a, b, generics, resolved);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn parts_mut(production: &mut Production) -> impl Iterator<Item = &mut crate::syntax::Part> {
    std::iter::once(&mut production.parts.0).chain(&mut production.parts.1)
}

fn packed_type(mut slots: Vec<syn::Type>) -> syn::Type {
    if slots.len() == 1 {
        slots.pop().unwrap()
    } else {
        parse_quote!((#(#slots,)*))
    }
}

struct Substitution<'a> {
    types: &'a HashMap<syn::Ident, syn::Type>,
    arguments: HashMap<syn::Ident, Atom>,
}

impl Substitution<'_> {
    fn production(&mut self, production: &mut Production) {
        for part in parts_mut(production) {
            self.atom(&mut part.part);
        }
    }

    fn atom(&mut self, atom: &mut Atom) {
        match atom {
            Atom::NonTerminal(name) => {
                if let Some(replacement) = self.arguments.get(name) {
                    *atom = replacement.clone();
                }
            }
            Atom::TypePterminal(ty) => self.visit_type_mut(ty),
            Atom::SpanCapture(body, ..) | Atom::Sub(body) => self.production(body),
            Atom::Choice(first, rest) => {
                self.production(first);
                for body in rest {
                    self.production(body);
                }
            }
            Atom::Library(_, args, _) => args.iter_mut().for_each(|body| self.production(body)),
            Atom::TemplateCall(_, types, args) => {
                types.iter_mut().for_each(|ty| self.visit_type_mut(ty));
                args.iter_mut().for_each(|body| self.production(body));
            }
            Atom::ValueCall(_, args) => args.iter_mut().for_each(|expr| self.visit_expr_mut(expr)),
            Atom::Bounded(body, min, max) => {
                self.atom(body);
                self.visit_expr_mut(min);
                if let Some(max) = max {
                    self.visit_expr_mut(max);
                }
            }
            Atom::LookAhead(body)
            | Atom::LookAheadNot(body)
            | Atom::Repeat(body)
            | Atom::Repeat1(body)
            | Atom::Optional(body) => self.atom(body),
            _ => {}
        }
    }
}

impl VisitMut for Substitution<'_> {
    fn visit_type_mut(&mut self, ty: &mut syn::Type) {
        if let syn::Type::Path(syn::TypePath { qself: None, path }) = ty {
            if let Some(replacement) = path.get_ident().and_then(|name| self.types.get(name)) {
                *ty = replacement.clone();
                return;
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }

    fn visit_expr_path_mut(&mut self, expr: &mut syn::ExprPath) {
        if expr.qself.is_none() && expr.path.leading_colon.is_none() && expr.path.segments.len() > 1
        {
            let first = &expr.path.segments[0].ident;
            if let Some(ty) = self.types.get(first) {
                let rest = expr.path.segments.iter().skip(1);
                let attrs = &expr.attrs;
                *expr = parse_quote! { #(#attrs)* <#ty>::#(#rest)::* };
                return;
            }
        }
        syn::visit_mut::visit_expr_path_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::syntax::{Mod, ParseIt};

    #[test]
    fn expanding_recursive_templates_return_a_compile_error() {
        let grammar: ParseIt = syn::parse_quote! {
            #[parser]
            mod grammar {
                pub Start -> () { Expand<empty> => (), }
                Expand<Part: ()> -> () { Expand<('a' Part)> => (), empty => (), }
            }
        };
        let Mod::Parser(grammar) = grammar.mods.into_iter().next().unwrap() else {
            panic!("expected parser module");
        };
        let error = grammar
            .compile()
            .err()
            .expect("the template should not expand forever");
        assert!(error
            .to_string()
            .contains("grammar template instantiation limit exceeded"));
    }
}
