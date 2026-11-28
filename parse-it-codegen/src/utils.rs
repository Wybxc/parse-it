use std::rc::Rc;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, ToTokens};
use syn::{punctuated::Punctuated, visit_mut::VisitMut, Token};

pub fn capture_ident() -> syn::Ident {
    format_ident!("__parse_it_capture", span = Span::mixed_site())
}

pub struct RewriteSelfVisitor {
    pub parse_macros: Rc<Vec<syn::Path>>,
    /// replace `self` with this ident
    pub self_ident: syn::Ident,
    /// whether `self` is referred
    pub referred_self: bool,
}

impl RewriteSelfVisitor {
    pub fn new(parse_macros: Rc<Vec<syn::Path>>) -> Self {
        Self {
            parse_macros,
            self_ident: capture_ident(),
            referred_self: false,
        }
    }
}

impl VisitMut for RewriteSelfVisitor {
    fn visit_expr_path_mut(&mut self, path: &mut syn::ExprPath) {
        if path.qself.is_none() && path.path.is_ident("self") {
            let ident = &mut path.path.segments[0].ident;
            let span = ident.span().resolved_at(self.self_ident.span());
            *ident = self.self_ident.clone();
            ident.set_span(span);
            self.referred_self = true;
        } else {
            syn::visit_mut::visit_expr_path_mut(self, path);
        }
    }

    fn visit_item_mut(&mut self, _: &mut syn::Item) {
        // Nested Rust items have their own scope, including any receiver named self.
    }

    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        if self.parse_macros.contains(&m.path) {
            struct MacroArgs(pub Vec<syn::Expr>);
            impl syn::parse::Parse for MacroArgs {
                fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
                    let args = Punctuated::<syn::Expr, Token![,]>::parse_terminated(input)?;
                    Ok(Self(args.into_iter().collect()))
                }
            }

            if let Ok(MacroArgs(mut args)) = syn::parse2::<MacroArgs>(m.tokens.clone()) {
                for expr in args.iter_mut() {
                    self.visit_expr_mut(expr);
                }
                m.tokens = TokenStream::new();
                for expr in args {
                    match expr {
                        syn::Expr::Lit(syn::ExprLit { attrs, lit }) if attrs.is_empty() => {
                            m.tokens.extend(lit.to_token_stream());
                        }
                        _ => {
                            m.tokens.extend(quote! { #expr });
                        }
                    }
                    m.tokens.extend(quote! {,});
                }
            }
        }
    }
}
