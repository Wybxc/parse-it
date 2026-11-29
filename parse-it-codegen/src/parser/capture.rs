use std::rc::Rc;

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{parse::Parser, punctuated::Punctuated, spanned::Spanned, visit::Visit};

use crate::{hash::HashSet, utils::capture_ident};

/// The ordered value slots of an expression. Each slot keeps its own Rust type.
#[derive(Default, Clone)]
pub(super) struct CaptureShape {
    slots: Vec<CaptureSlot>,
}

#[derive(Clone)]
struct CaptureSlot {
    ty: TypeExpr,
    origin: Span,
    binding: Option<Rc<Binding>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct BindingId(pub(super) usize);

struct Binding {
    id: BindingId,
    pattern: Box<syn::Pat>,
    names: Vec<syn::Ident>,
}

/// Capture types before rustc checks concrete Rust expressions.
#[derive(Clone, PartialEq)]
pub(super) enum TypeExpr {
    Character,
    Lexeme,
    Rust(Rc<syn::Type>),
    Rule(syn::Ident),
    Tuple(Rc<[TypeExpr]>),
    Optional(Rc<TypeExpr>),
    Repeated(Rc<TypeExpr>),
    Spanned(Rc<TypeExpr>),
    Choice(Rc<[TypeExpr]>),
    Unknown,
}

impl TypeExpr {
    fn resolve(
        &self,
        span: Span,
        runtime: &TokenStream,
        rule: &mut impl FnMut(&syn::Ident) -> Option<syn::Type>,
    ) -> Option<syn::Type> {
        use syn::parse_quote_spanned as ty;
        Some(match self {
            Self::Character => ty!(span=> char),
            Self::Lexeme => ty!(span=> &'src str),
            Self::Rust(ty) => (**ty).clone(),
            Self::Rule(name) => rule(name)?,
            Self::Tuple(slots) => {
                let slots = slots
                    .iter()
                    .map(|slot| slot.resolve(span, runtime, rule))
                    .collect::<Option<Vec<_>>>()?;
                ty!(span=> (#(#slots),*))
            }
            Self::Optional(value) => {
                let value = value.resolve(span, runtime, rule)?;
                ty!(span=> ::std::option::Option<#value>)
            }
            Self::Repeated(value) => {
                let value = value.resolve(span, runtime, rule)?;
                ty!(span=> ::std::vec::Vec<#value>)
            }
            Self::Spanned(value) => {
                let value = value.resolve(span, runtime, rule)?;
                ty!(span=> #runtime::Spanned<#value>)
            }
            Self::Choice(alternatives) => {
                let mut alternatives = alternatives.iter();
                let first = alternatives.next()?.resolve(span, runtime, rule)?;
                for alternative in alternatives {
                    if alternative.resolve(span, runtime, rule)? != first {
                        return None;
                    }
                }
                first
            }
            Self::Unknown => return None,
        })
    }
}

impl CaptureShape {
    pub(super) fn value(ty: TypeExpr, origin: Span) -> Self {
        Self {
            slots: vec![CaptureSlot {
                ty,
                origin,
                binding: None,
            }],
        }
    }

    pub(super) fn bound(&self, pattern: Box<syn::Pat>, id: BindingId) -> Self {
        let origin = pattern.span();
        let names = bindings_of(&pattern);
        Self {
            slots: vec![CaptureSlot {
                ty: self.materialized(),
                origin,
                binding: Some(Rc::new(Binding { id, pattern, names })),
            }],
        }
    }

    pub(super) fn materialized(&self) -> TypeExpr {
        match &self.slots[..] {
            [slot] => slot.ty.clone(),
            slots => TypeExpr::Tuple(slots.iter().map(|slot| slot.ty.clone()).collect()),
        }
    }

    pub(super) fn rust_type(
        &self,
        span: Span,
        runtime: &TokenStream,
        rule: &mut impl FnMut(&syn::Ident) -> Option<syn::Type>,
    ) -> Option<syn::Type> {
        self.materialized().resolve(
            self.slots.first().map_or(span, |slot| slot.origin),
            runtime,
            rule,
        )
    }

    pub(super) fn rust_slots(
        &self,
        runtime: &TokenStream,
        rule: &mut impl FnMut(&syn::Ident) -> Option<syn::Type>,
    ) -> Option<Vec<syn::Type>> {
        self.slots
            .iter()
            .map(|slot| slot.ty.resolve(slot.origin, runtime, rule))
            .collect()
    }

    pub(super) fn into_argument(mut self, types: Option<&[syn::Type]>) -> Self {
        if let Some(types) = types {
            debug_assert_eq!(self.slots.len(), types.len());
            for (slot, ty) in self.slots.iter_mut().zip(types) {
                slot.ty = TypeExpr::Rust(Rc::new(ty.clone()));
            }
        }
        for slot in &mut self.slots {
            slot.binding = None;
        }
        self
    }

    pub(super) fn repeated(&self, optional: bool, origin: Span) -> Self {
        if self.is_empty() {
            return Self::default();
        }
        let value = Rc::new(self.materialized());
        let ty = if optional {
            TypeExpr::Optional(value)
        } else {
            TypeExpr::Repeated(value)
        };
        Self::value(ty, origin)
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub(super) fn extend(&mut self, other: &Self) {
        self.slots.extend(other.slots.iter().cloned());
    }

    pub(super) fn choice(branches: &[super::core::Node]) -> Self {
        let mut shape = branches[0].captures.clone();
        for (index, slot) in shape.slots.iter_mut().enumerate() {
            slot.binding = None;
            let alternatives = branches
                .iter()
                .map(|branch| &branch.captures.slots[index].ty);
            if !alternatives.clone().all(|ty| *ty == slot.ty) {
                slot.ty = TypeExpr::Choice(alternatives.cloned().collect());
            }
        }
        shape
    }

    pub(super) fn names(&self) -> impl Iterator<Item = syn::Ident> + '_ {
        self.slots
            .iter()
            .filter_map(|slot| slot.binding.as_ref())
            .flat_map(|binding| binding.names.iter().cloned())
    }

    pub(super) fn take_bindings(&self, references: &mut References) -> HashSet<BindingId> {
        let mut needed = HashSet::default();
        if references.is_empty() {
            return needed;
        }
        for binding in self
            .slots
            .iter()
            .rev()
            .filter_map(|slot| slot.binding.as_ref())
        {
            for name in &binding.names {
                if references.remove(name) {
                    needed.insert(binding.id);
                }
            }
        }
        needed
    }

    pub(super) fn bind_sequence(
        &self,
        storage: Vec<syn::Ident>,
        scope: &SequenceScope<'_>,
        runtime: &TokenStream,
    ) -> SequenceBindings {
        let mut patterns = Vec::with_capacity(storage.len());
        let mut setup = TokenStream::new();
        let mut values = Vec::new();
        for (slot, temp) in self.slots.iter().zip(storage) {
            let desired = slot.binding.as_ref().filter(|binding| {
                scope.later.contains(&binding.id)
                    || scope
                        .boundary
                        .iter()
                        .any(|bindings| bindings.contains(&binding.id))
            });
            let Some(binding) = desired else {
                patterns.push(quote!(#temp));
                if scope.materialize {
                    values.push(quote!(#temp));
                }
                continue;
            };
            let pattern = &binding.pattern;
            if !scope.materialize {
                patterns.push(quote!(#pattern));
            } else if let Some(name) = reusable_owner(pattern, scope.shadowed) {
                patterns.push(quote!(#pattern));
                values.push(quote!(#name));
            } else {
                patterns.push(quote!(#temp));
                setup.extend(quote_spanned! {pattern.span()=>
                    let #pattern = #runtime::parser::copy_named_capture(&#temp);
                });
                values.push(quote!(#temp));
            }
        }
        SequenceBindings {
            pattern: materialize(patterns),
            setup,
            values,
        }
    }

    pub(super) fn bind_action(
        &self,
        parsed: &syn::Ident,
        aggregate: bool,
        references: &References,
        runtime: &TokenStream,
    ) -> TokenStream {
        let whole = capture_ident();
        let target = if aggregate { &whole } else { parsed };
        let needed = self.take_bindings(&mut references.clone());
        let bindings = self.slots.iter().enumerate().filter_map(|(i, slot)| {
            let binding = slot.binding.as_ref()?;
            if !needed.contains(&binding.id) {
                return None;
            }
            let pattern = &binding.pattern;
            let field = if self.len() == 1 {
                quote!(#target)
            } else {
                let index = syn::Index::from(i);
                quote!(#target.#index)
            };
            Some(if aggregate {
                quote_spanned! { pattern.span()=> let #pattern = #runtime::parser::copy_named_capture(&#field); }
            } else {
                quote_spanned! { pattern.span()=> let #pattern = #field; }
            })
        });
        let bind_self = aggregate.then(|| quote!(let #whole = #parsed;));
        quote! {
            #bind_self
            #(#bindings)*
        }
    }
}

pub(super) struct SequenceScope<'a> {
    pub(super) materialize: bool,
    pub(super) later: &'a HashSet<BindingId>,
    pub(super) boundary: &'a [&'a HashSet<BindingId>],
    pub(super) shadowed: &'a HashSet<syn::Ident>,
}

pub(super) struct SequenceBindings {
    pub(super) pattern: TokenStream,
    pub(super) setup: TokenStream,
    pub(super) values: Vec<TokenStream>,
}

fn reusable_owner<'a>(
    pattern: &'a syn::Pat,
    shadowed: &HashSet<syn::Ident>,
) -> Option<&'a syn::Ident> {
    let syn::Pat::Ident(binding) = pattern else {
        return None;
    };
    (binding.by_ref.is_none() && binding.subpat.is_none() && !shadowed.contains(&binding.ident))
        .then_some(&binding.ident)
}

pub(super) fn materialize(mut parts: Vec<TokenStream>) -> TokenStream {
    match parts.len() {
        0 => quote!(()),
        1 => parts.pop().unwrap(),
        _ => quote!((#(#parts),*)),
    }
}

pub(super) fn bindings_of(pattern: &syn::Pat) -> Vec<syn::Ident> {
    #[derive(Default)]
    struct Bindings(Vec<syn::Ident>);

    impl<'ast> Visit<'ast> for Bindings {
        fn visit_pat_ident(&mut self, pattern: &'ast syn::PatIdent) {
            if !self.0.contains(&pattern.ident) {
                self.0.push(pattern.ident.clone());
            }
            syn::visit::visit_pat_ident(self, pattern);
        }
    }

    let mut bindings = Bindings::default();
    bindings.visit_pat(pattern);
    bindings.0
}

#[derive(Clone, Default)]
pub(super) struct References {
    names: HashSet<String>,
}

impl References {
    pub(super) fn extend(&mut self, other: &Self) {
        self.names.extend(other.names.iter().cloned());
    }

    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub(super) fn contains(&self, name: &syn::Ident) -> bool {
        self.contains_name(&name.to_string())
    }

    pub(super) fn contains_name(&self, name: &str) -> bool {
        self.names.contains(name.strip_prefix("r#").unwrap_or(name))
    }

    pub(super) fn remove(&mut self, name: &syn::Ident) -> bool {
        let name = name.to_string();
        self.names.remove(name.strip_prefix("r#").unwrap_or(&name))
    }

    fn remember(&mut self, name: &str) {
        self.names
            .insert(name.strip_prefix("r#").unwrap_or(name).into());
    }

    fn visit_format(&mut self, item: &syn::Macro) -> Option<()> {
        let name = item.path.segments.last()?.ident.to_string();
        let format_argument = match name.as_str() {
            "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "panic"
            | "unreachable" | "todo" | "unimplemented" => 0,
            "write" | "writeln" | "assert" | "debug_assert" => 1,
            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
            _ => return None,
        };
        let args = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
            .parse2(item.tokens.clone())
            .ok()?;
        let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(literal),
            ..
        }) = args.iter().nth(format_argument)?
        else {
            return None;
        };
        let mut explicit = HashSet::default();
        for (index, expression) in args.iter().enumerate() {
            if index > format_argument {
                if let syn::Expr::Assign(assignment) = expression {
                    if let syn::Expr::Path(path) = &*assignment.left {
                        if let Some(name) = path.path.get_ident() {
                            explicit.insert(name.to_string());
                            self.visit_expr(&assignment.right);
                            continue;
                        }
                    }
                }
            }
            self.visit_expr(expression);
        }
        let format = literal.value();
        let mut tail = format.as_str();
        while let Some((_, next)) = tail.split_once('{') {
            if let Some(escaped) = next.strip_prefix('{') {
                tail = escaped;
                continue;
            }
            let Some((field, next_field)) = next.split_once('}') else {
                break;
            };
            tail = next_field;
            let (argument, spec) = field.split_once(':').unwrap_or((field, ""));
            let width_and_precision = spec.split_inclusive('$').filter_map(|spec| {
                let prefix = spec.strip_suffix('$')?;
                prefix
                    .rsplit(|ch: char| ch != '_' && !ch.is_alphanumeric())
                    .next()
            });
            for capture in std::iter::once(argument.trim()).chain(width_and_precision) {
                if syn::parse_str::<syn::Ident>(capture).is_ok() && !explicit.contains(capture) {
                    self.remember(capture);
                }
            }
        }
        Some(())
    }

    fn visit_tokens(&mut self, input: TokenStream) {
        for token in input {
            match token {
                proc_macro2::TokenTree::Group(group) => self.visit_tokens(group.stream()),
                proc_macro2::TokenTree::Ident(ident) => {
                    self.remember(&ident.to_string());
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for References {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if let Some(name) = path.path.get_ident() {
            self.remember(&name.to_string());
        }
    }

    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        if self.visit_format(item).is_none() {
            self.visit_tokens(item.tokens.clone());
        }
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        if let syn::Item::Macro(mac) = item {
            self.visit_tokens(mac.mac.tokens.clone());
        }
    }
}

pub(super) fn generated(name: &str) -> syn::Ident {
    syn::Ident::new(name, Span::mixed_site())
}
