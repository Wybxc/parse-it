//! Instantiate grammar templates before loading any analysis tables.

use std::rc::Rc;

use proc_macro2::Span;
use quote::{format_ident, ToTokens};
use syn::{parse_quote, visit_mut::VisitMut};

use crate::{
    hash::{HashMap, HashSet},
    syntax::{Atom, Capture, GrammarArgument, Parser, ParserMod, Production, RustModule, Template},
};

pub(super) fn instantiate(module: &mut ParserMod) -> syn::Result<()> {
    if module
        .parsers
        .iter()
        .all(|rule| rule.template.is_none() && !matches!(rule.ty, syn::Type::Infer(_)))
    {
        return Ok(());
    }

    let alias = super::backend::runtime_alias();
    let runtime = quote::quote!(#alias);
    let mut engine = Engine {
        runtime,
        gates: module
            .modules
            .iter()
            .map(|scope| {
                RustModule::gates(&module.modules, &scope.path)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .collect(),
        ..Engine::default()
    };
    for external in &module.externals {
        engine.names.insert(external.name.clone());
        engine.externals.insert(external.name.clone());
        engine.scopes.insert(external.name.clone(), external.scope);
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
    for (scope, alias) in engine.type_links {
        module.modules[scope].type_links.push(alias);
    }
    for (scope, check) in engine.type_checks {
        module.modules[scope].type_checks.push(check);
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
    shapes: super::frontend::ShapeCache,
    expressions: HashMap<Expression, usize>,
    expression_sizes: Vec<usize>,
    type_links: Vec<(usize, syn::ItemType)>,
    anchored_types: HashMap<TypeOrigin, syn::Type>,
    gates: Vec<Vec<syn::Attribute>>,
    type_checks: Vec<(usize, syn::ItemFn)>,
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
    gates: Vec<syn::Attribute>,
    types: Vec<syn::Type>,
    arguments: Vec<usize>,
}

#[derive(PartialEq, Eq, Hash)]
struct TypeOrigin {
    scope: usize,
    gates: Vec<syn::Attribute>,
    ty: syn::Type,
}

#[derive(Clone, Copy)]
struct Site<'a> {
    scope: usize,
    gates: &'a [syn::Attribute],
}

#[derive(Default)]
struct ArgumentTypes {
    slots: Option<Rc<[syn::Type]>>,
    output: Option<syn::Type>,
}

// Intern grammar structure instead of repeatedly printing an expanded
// expression. A forwarded argument is a shared subtree of the key.
#[derive(PartialEq, Eq, Hash)]
enum Expression {
    Production(Vec<(String, usize)>),
    Leaf(String),
    Operation(String, Vec<usize>),
    Scoped(usize, usize),
    Argument(usize),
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
        let mut gates = parser.gates.clone();
        for additional in &self.gates[parser.scope] {
            if !gates.contains(additional) {
                gates.push(additional.clone());
            }
        }
        let site = Site {
            scope: parser.scope,
            gates: &gates,
        };
        for rule in &mut parser.rules {
            self.expand_production(&mut rule.production, site)?;
        }
        Ok(())
    }

    fn expand_production(
        &mut self,
        production: &mut Production,
        site: Site<'_>,
    ) -> syn::Result<()> {
        for part in parts_mut(production) {
            self.expand_atom(&mut part.part, site)?;
        }
        Ok(())
    }

    fn expand_atom(&mut self, atom: &mut Atom, site: Site<'_>) -> syn::Result<()> {
        if let Atom::TemplateCall(name, explicit, arguments) = atom {
            for argument in arguments.iter_mut() {
                self.expand_production(argument, site)?;
            }
            *atom = Atom::NonTerminal(self.resolve(name, explicit, arguments, site)?);
            return Ok(());
        }
        match atom {
            Atom::Sub(body) | Atom::SpanCapture(body, ..) => self.expand_production(body, site),
            Atom::Choice(first, rest) => {
                self.expand_production(first, site)?;
                rest.iter_mut()
                    .try_for_each(|body| self.expand_production(body, site))
            }
            Atom::List { args, .. } => args
                .iter_mut()
                .try_for_each(|body| self.expand_production(body, site)),
            Atom::Repeat(body)
            | Atom::Repeat1(body)
            | Atom::Optional(body)
            | Atom::Bounded(body, ..)
            | Atom::LookAhead(body)
            | Atom::LookAheadNot(body) => self.expand_atom(body, site),
            _ => Ok(()),
        }
    }

    fn resolve(
        &mut self,
        name: &syn::Ident,
        explicit: &[syn::Type],
        arguments: &[Production],
        site: Site<'_>,
    ) -> syn::Result<syn::Ident> {
        let caller_scope = site.scope;
        let mut parser = self
            .templates
            .get(name)
            .ok_or_else(|| syn::Error::new(name.span(), "undefined grammar template"))?
            .clone();
        let template = parser.template.take().unwrap();
        let intrinsic_gates = &self.gates[parser.scope];
        let gates = site
            .gates
            .iter()
            .filter(|gate| !intrinsic_gates.contains(gate))
            .cloned()
            .collect::<Vec<_>>();
        let actuals: Vec<_> = arguments
            .iter()
            .map(|body| {
                let uses_rust_scope = argument_uses_rust_scope(body, &self.externals);
                let scope =
                    (caller_scope != parser.scope && uses_rust_scope).then_some(caller_scope);
                let key = self.argument_key(body, scope);
                (body, scope, key, uses_rust_scope)
            })
            .collect();
        if actuals
            .iter()
            .any(|&(_, _, key, _)| self.expression_sizes[key] > 65_536)
        {
            return Err(expansion_limit(name.span()));
        }
        let mut values = Vec::with_capacity(actuals.len());
        for ((body, origin, key, _), parameter) in actuals.iter().zip(&template.arguments) {
            if origin.is_none() && matches!(parameter.ty, syn::Type::Infer(_)) {
                values.push(ArgumentTypes::default());
                continue;
            }
            let shape_key = (caller_scope, *key);
            let shape = if let Some(known) = self.shapes.get(&shape_key) {
                known.clone()
            } else {
                let shape = super::frontend::project_captures(body, &self.shapes).map(Rc::new);
                self.shapes.insert(shape_key, shape.clone());
                shape
            };
            let (slots, output) = if let Some(origin) = origin {
                let slots = shape.as_deref().and_then(|shape| self.capture_slots(shape, *origin))
                    .ok_or_else(|| syn::Error::new(body.parts.0.part.first_token_span(),
                        "give this template argument a named rule with an explicit output type so its Rust captures can cross modules"))?;
                let slots: Rc<[syn::Type]> = slots
                    .into_iter()
                    .map(|ty| self.anchor_type(*origin, site.gates, ty))
                    .collect();
                let output = materialized_type(&slots);
                (Some(slots), Some(output))
            } else {
                (
                    None,
                    shape.as_deref().and_then(|shape| {
                        self.resolve_shape(
                            shape,
                            body.parts.0.part.first_token_span(),
                            parser.scope,
                        )
                    }),
                )
            };
            values.push(ArgumentTypes { slots, output });
        }
        let explicit = if caller_scope == parser.scope {
            std::borrow::Cow::Borrowed(explicit)
        } else {
            std::borrow::Cow::Owned(
                explicit
                    .iter()
                    .cloned()
                    .map(|ty| self.anchor_type(caller_scope, site.gates, ty))
                    .collect(),
            )
        };
        let types = self.types(&template, &explicit, &values, name.span())?;
        let key = Key {
            name: name.clone(),
            gates: gates.clone(),
            types: template
                .types
                .iter()
                .map(|name| types[name].clone())
                .collect(),
            arguments: actuals.iter().map(|&(_, _, key, _)| key).collect(),
        };
        if let Some(instance) = self.instances.get(&key) {
            return Ok(instance.clone());
        }
        if self.depth >= 48 || self.instances.len() >= 4096 {
            return Err(expansion_limit(name.span()));
        }

        let instance = self.new_name(name.span());
        self.instances.insert(key, instance.clone());
        parser.name = instance.clone();
        parser.vis = syn::Visibility::Inherited;
        parser.entry_name = None;
        parser.gates = gates;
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
        for (
            (parameter, (body, scope, identity, uses_rust_scope)),
            ArgumentTypes {
                slots,
                output: actual,
            },
        ) in template.arguments.into_iter().zip(actuals).zip(values)
        {
            let mut ty = parameter.ty;
            substitution.visit_type_mut(&mut ty);
            let constraint = if matches!(ty, syn::Type::Infer(_)) {
                None
            } else if let Some(actual) = actual {
                if actual != ty {
                    let check = self.new_name(parameter.name.span());
                    let gates = &parser.gates;
                    self.type_checks.push((
                        parser.scope,
                        parse_quote! {
                            #(#gates)*
                            #[allow(dead_code)]
                            fn #check<'src>(value: #actual) -> #ty { value }
                        },
                    ));
                }
                None
            } else {
                Some(Box::new(ty))
            };
            let argument = match &body.parts {
                (
                    crate::syntax::Part {
                        capture: Capture::NotSpecified,
                        part: Atom::Argument(argument),
                    },
                    rest,
                ) if rest.is_empty() && scope.is_none() && constraint.is_none() => argument.clone(),
                _ => Rc::new(GrammarArgument {
                    body: Rc::new(body.clone()),
                    identity,
                    shape_scope: caller_scope,
                    uses_rust_scope,
                    scope,
                    slots,
                    constraint,
                }),
            };
            substitution
                .arguments
                .insert(parameter.name, Atom::Argument(argument));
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
        arguments: &[ArgumentTypes],
        span: Span,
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
                if let Some(ty) = &argument.output {
                    infer(&parameter.ty, ty, &template.types, &mut resolved);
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
            let ty = self.capture_output(&rule.production, parser.scope)?;
            if output.as_ref().is_some_and(|old| old != &ty) {
                return None;
            }
            output = Some(ty);
        }
        output
    }

    fn capture_output(&mut self, production: &Production, scope: usize) -> Option<syn::Type> {
        let shape = super::frontend::project_captures(production, &self.shapes)?;
        self.resolve_shape(&shape, production.parts.0.part.first_token_span(), scope)
    }

    fn resolve_shape(
        &mut self,
        shape: &super::capture::CaptureShape,
        span: Span,
        scope: usize,
    ) -> Option<syn::Type> {
        let runtime = self.runtime.clone();
        shape.rust_type(span, &runtime, &mut |name| self.rule_output(name, scope))
    }

    fn capture_slots(
        &mut self,
        shape: &super::capture::CaptureShape,
        scope: usize,
    ) -> Option<Vec<syn::Type>> {
        let runtime = self.runtime.clone();
        shape.rust_slots(&runtime, &mut |name| self.rule_output(name, scope))
    }

    fn rule_output(&mut self, name: &syn::Ident, scope: usize) -> Option<syn::Type> {
        let output = self.inferred_output(name)?;
        if self.scopes.get(name).is_some_and(|origin| *origin != scope)
            && !scope_independent(&output)
        {
            let alias = super::backend::output_alias(name);
            Some(parse_quote!(#alias<'src>))
        } else {
            Some(output)
        }
    }

    fn anchor_type(&mut self, scope: usize, gates: &[syn::Attribute], ty: syn::Type) -> syn::Type {
        if scope_independent(&ty) {
            return ty;
        }
        let key = TypeOrigin {
            scope,
            gates: gates.to_vec(),
            ty,
        };
        if let Some(alias) = self.anchored_types.get(&key) {
            return alias.clone();
        }
        let index = self.type_links.len();
        let alias = format_ident!("__ParseItArgumentType{index}", span = Span::mixed_site());
        let ty = &key.ty;
        self.type_links.push((
            scope,
            parse_quote! {
                #(#gates)*
                #[allow(dead_code)]
                pub(crate) type #alias<'src> = #ty;
            },
        ));
        let ty: syn::Type = parse_quote!(#alias<'src>);
        self.anchored_types.insert(key, ty.clone());
        ty
    }

    fn intern(&mut self, expression: Expression) -> usize {
        let size = match &expression {
            Expression::Production(parts) => {
                1 + parts
                    .iter()
                    .map(|(_, id)| self.expression_sizes[*id])
                    .sum::<usize>()
            }
            Expression::Operation(_, children) => {
                1 + children
                    .iter()
                    .map(|id| self.expression_sizes[*id])
                    .sum::<usize>()
            }
            Expression::Scoped(_, child) | Expression::Argument(child) => {
                1 + self.expression_sizes[*child]
            }
            Expression::Leaf(_) => 1,
        }
        .min(65_537);
        let id = self.expression_sizes.len();
        *self.expressions.entry(expression).or_insert_with(|| {
            self.expression_sizes.push(size);
            id
        })
    }

    fn argument_key(&mut self, body: &Production, scope: Option<usize>) -> usize {
        let body = self.key(body);
        if let Some(scope) = scope {
            self.intern(Expression::Scoped(scope, body))
        } else {
            body
        }
    }

    fn key(&mut self, production: &Production) -> usize {
        if production.parts.1.is_empty()
            && matches!(production.parts.0.capture, Capture::NotSpecified)
        {
            match &production.parts.0.part {
                Atom::Sub(body) => return self.key(body),
                Atom::Argument(argument) => return argument.identity,
                _ => {}
            }
        }
        let parts = production
            .parts()
            .map(|part| {
                let capture = match &part.capture {
                    Capture::Loud => "@".to_owned(),
                    Capture::Silent => "~".to_owned(),
                    Capture::NotSpecified => String::new(),
                    Capture::Named(pattern, loud) => format!("{}:{loud}", render(pattern.as_ref())),
                };
                (capture, self.atom_key(&part.part))
            })
            .collect();
        self.intern(Expression::Production(parts))
    }

    fn atom_key(&mut self, atom: &Atom) -> usize {
        use Expression::{Argument, Leaf, Operation};
        let key = match atom {
            Atom::Empty(_) => Leaf("empty".into()),
            Atom::End(_) => Leaf("end".into()),
            Atom::Cut(_) => Leaf("cut".into()),
            Atom::Terminal(lit) => Leaf(format!("literal {}", render(lit))),
            Atom::Expect(lit, strategy) => Leaf(format!("expect {strategy:?} {}", render(lit))),
            Atom::PatTerminal(pat) => Leaf(format!("pattern {}", render(pat))),
            Atom::TypePterminal(ty) => Leaf(format!("type {}", render(ty))),
            Atom::NonTerminal(name) => Leaf(format!("call {name}")),
            Atom::ValueCall(name, args) => Leaf(format!(
                "call {name} {:?}",
                args.iter().map(render).collect::<Vec<_>>()
            )),
            Atom::TemplateCall(..) => unreachable!("arguments are resolved before keying"),
            Atom::Sub(body) => Operation("group".into(), vec![self.key(body)]),
            Atom::Argument(argument) => Argument(argument.identity),
            Atom::SpanCapture(body, lexeme, _) => {
                Operation(format!("span {lexeme}"), vec![self.key(body)])
            }
            Atom::Choice(first, rest) => Operation(
                "choice".into(),
                std::iter::once(first.as_ref())
                    .chain(rest)
                    .map(|body| self.key(body))
                    .collect(),
            ),
            Atom::List {
                args,
                required,
                trailing,
                ..
            } => Operation(
                format!("list {required} {trailing}"),
                args.iter().map(|body| self.key(body)).collect(),
            ),
            Atom::Repeat(body) => Operation("zero or more".into(), vec![self.atom_key(body)]),
            Atom::Repeat1(body) => Operation("one or more".into(), vec![self.atom_key(body)]),
            Atom::Optional(body) => Operation("optional".into(), vec![self.atom_key(body)]),
            Atom::LookAhead(body) => Operation("positive".into(), vec![self.atom_key(body)]),
            Atom::LookAheadNot(body) => Operation("negative".into(), vec![self.atom_key(body)]),
            Atom::Bounded(body, min, max) => Operation(
                format!(
                    "bounded {:?} {:?}",
                    render(min.as_ref()),
                    max.as_deref().map(render)
                ),
                vec![self.atom_key(body)],
            ),
        };
        self.intern(key)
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
                    .all(|segment| match &segment.arguments {
                        syn::PathArguments::None => true,
                        syn::PathArguments::AngleBracketed(args) => {
                            args.args.iter().all(|arg| match arg {
                                syn::GenericArgument::Type(ty) => scope_independent(ty),
                                syn::GenericArgument::Lifetime(_) => true,
                                _ => false,
                            })
                        }
                        _ => false,
                    })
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
            Atom::Argument(argument) => {
                argument.scope.is_none()
                    && (argument.uses_rust_scope || argument.constraint.is_some())
            }
            Atom::Sub(body) | Atom::SpanCapture(body, ..) => {
                argument_uses_rust_scope(body, externals)
            }
            Atom::Choice(first, rest) => {
                argument_uses_rust_scope(first, externals)
                    || rest
                        .iter()
                        .any(|body| argument_uses_rust_scope(body, externals))
            }
            Atom::List { args, .. } => args
                .iter()
                .any(|body| argument_uses_rust_scope(body, externals)),
            Atom::TemplateCall(_, _, args) => args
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

fn expansion_limit(span: Span) -> syn::Error {
    syn::Error::new(
        span,
        "grammar template instantiation limit exceeded (an expanding recursive template is likely)",
    )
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

pub(super) fn materialized_type(types: &[syn::Type]) -> syn::Type {
    match types {
        [one] => one.clone(),
        _ => parse_quote!((#(#types),*)),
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
            Atom::List { args, .. } => args.iter_mut().for_each(|body| self.production(body)),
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
        for body in [quote::quote!('a' Part), quote::quote!(Part Part)] {
            let grammar: ParseIt = syn::parse_quote! {
                #[parser]
                mod grammar {
                    pub Start -> () { Expand<empty> => (), }
                    Expand<Part: ()> -> () { Expand<(#body)> => (), empty => (), }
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
}
