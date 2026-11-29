use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{parse::Parser, punctuated::Punctuated, spanned::Spanned, visit::Visit};

use crate::{hash::HashSet, utils::capture_ident};

/// The ordered value slots of an expression. Each slot keeps its own Rust type.
#[derive(Default, Clone)]
pub(super) struct CaptureShape {
    slots: Vec<Option<Box<syn::Pat>>>,
}

impl CaptureShape {
    pub(super) fn value() -> Self {
        Self { slots: vec![None] }
    }

    pub(super) fn bound(pattern: Box<syn::Pat>) -> Self {
        Self {
            slots: vec![Some(pattern)],
        }
    }

    pub(super) fn from_names(names: &[syn::Ident]) -> Self {
        let slots = names
            .iter()
            .map(|name| Some(Box::new(syn::parse_quote!(#name))))
            .collect();
        Self { slots }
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

    pub(super) fn anonymous(&self) -> Self {
        Self {
            slots: vec![None; self.len()],
        }
    }

    pub(super) fn names(&self) -> impl Iterator<Item = syn::Ident> + '_ {
        self.slots
            .iter()
            .flatten()
            .flat_map(|pattern| bindings_of(pattern))
    }

    pub(super) fn needed_by(&self, references: &References) -> bool {
        self.slots.iter().flatten().any(|pattern| {
            bindings_of(pattern)
                .iter()
                .any(|name| references.contains(name))
        })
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
            let desired = slot.as_ref().filter(|pattern| {
                bindings_of(pattern).iter().any(|name| {
                    scope.later.contains(name)
                        || (!scope.materialize
                            && scope.action.is_some_and(|uses| uses.contains(name)))
                })
            });
            let Some(pattern) = desired else {
                patterns.push(quote!(#temp));
                if scope.materialize {
                    values.push(quote!(#temp));
                }
                continue;
            };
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
        if !aggregate {
            let patterns = self
                .slots
                .iter()
                .map(|slot| match slot {
                    Some(pattern)
                        if bindings_of(pattern)
                            .iter()
                            .any(|name| references.contains(name)) =>
                    {
                        quote!(#pattern)
                    }
                    _ => quote!(_),
                })
                .collect();
            let pattern = materialize(patterns);
            return quote! { let #pattern = #parsed; };
        }

        let whole = capture_ident();
        let bindings = self.slots.iter().enumerate().filter_map(|(i, slot)| {
            let pattern = slot.as_ref()?;
            if !bindings_of(pattern)
                .iter()
                .any(|name| references.contains(name))
            {
                return None;
            }
            let field = if self.len() == 1 {
                quote!(#whole)
            } else {
                let index = syn::Index::from(i);
                quote!(#whole.#index)
            };
            Some(quote_spanned! { pattern.span() =>
                let #pattern = #runtime::parser::copy_named_capture(&#field);
            })
        });
        quote! {
            let #whole = #parsed;
            #(#bindings)*
        }
    }
}

pub(super) struct SequenceScope<'a> {
    pub(super) materialize: bool,
    pub(super) later: &'a References,
    pub(super) action: Option<&'a References>,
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
