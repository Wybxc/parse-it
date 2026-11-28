use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{spanned::Spanned, visit::Visit};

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

    pub(super) fn bind_early(
        &self,
        values: &[TokenStream],
        references: &References,
        checking: bool,
        runtime: &TokenStream,
    ) -> TokenStream {
        let declarations = self.slots.iter().zip(values).filter_map(|(slot, value)| {
            let pattern = slot.as_ref()?;
            if !bindings_of(pattern).iter().any(|name| references.contains(name)) {
                return None;
            }
            Some(if checking {
                quote_spanned! {pattern.span()=> let #pattern = #value; }
            } else {
                quote_spanned! {pattern.span()=> let #pattern = #runtime::parser::copy_named_capture(&#value); }
            })
        });
        quote!(#(#declarations)*)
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
    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub(super) fn contains(&self, name: &syn::Ident) -> bool {
        self.contains_name(&name.to_string())
    }

    pub(super) fn contains_name(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    fn visit_tokens(&mut self, input: TokenStream) {
        for token in input {
            match token {
                proc_macro2::TokenTree::Group(group) => self.visit_tokens(group.stream()),
                proc_macro2::TokenTree::Ident(ident) => {
                    self.names.insert(ident.to_string());
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for References {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if let Some(name) = path.path.get_ident() {
            self.names.insert(name.to_string());
        }
    }

    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        self.visit_tokens(item.tokens.clone());
    }

    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

pub(super) fn generated(name: &str) -> syn::Ident {
    syn::Ident::new(name, Span::mixed_site())
}
