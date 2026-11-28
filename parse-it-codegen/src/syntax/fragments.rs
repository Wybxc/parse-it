use std::{
    fs,
    path::{Component, PathBuf},
    str::FromStr,
};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::{Item, LitStr};

pub(super) struct Fragments {
    pub(super) tokens: TokenStream,
    pub(super) dependencies: Vec<Item>,
}

impl Fragments {
    pub(super) fn load(tokens: TokenStream) -> syn::Result<Self> {
        let mut dependencies = Vec::new();
        let tokens = expand(tokens, &mut Vec::new(), &mut dependencies)?;
        Ok(Self {
            tokens,
            dependencies,
        })
    }
}

fn expand(
    tokens: TokenStream,
    stack: &mut Vec<PathBuf>,
    dependencies: &mut Vec<Item>,
) -> syn::Result<TokenStream> {
    let mut output = TokenStream::new();
    let mut input = tokens.into_iter().peekable();
    let mut at_item_boundary = true;
    while let Some(token) = input.next() {
        if at_item_boundary
            && matches!(&token, TokenTree::Ident(ident) if ident == "include")
            && matches!(input.peek(), Some(TokenTree::Punct(punct)) if punct.as_char() == '!')
        {
            input.next();
            let Some(TokenTree::Group(group)) = input.next() else {
                return Err(syn::Error::new(
                    token.span(),
                    "expected include!(\"path.pit\");",
                ));
            };
            if group.delimiter() != Delimiter::Parenthesis {
                return Err(syn::Error::new(
                    group.span(),
                    "expected a parenthesized include path",
                ));
            }
            let relative = syn::parse2::<LitStr>(group.stream())?;
            if !matches!(input.next(), Some(TokenTree::Punct(punct)) if punct.as_char() == ';') {
                return Err(syn::Error::new(
                    group.span(),
                    "expected a semicolon after the grammar include",
                ));
            }
            let path = fragment_path(&relative)?;
            if stack.contains(&path) {
                return Err(syn::Error::new(
                    relative.span(),
                    format!("cyclic grammar include for {}", path.display()),
                ));
            }
            let source = fs::read_to_string(&path).map_err(|error| {
                syn::Error::new(
                    relative.span(),
                    format!(
                        "could not read grammar fragment {} ({error})",
                        path.display()
                    ),
                )
            })?;
            let fragment = TokenStream::from_str(&source).map_err(|error| {
                syn::Error::new(
                    relative.span(),
                    format!(
                        "invalid tokens in grammar fragment {} ({error})",
                        path.display()
                    ),
                )
            })?;
            let dependency = LitStr::new(&path.to_string_lossy(), relative.span());
            dependencies
                .push(syn::parse_quote! { const _: &str = ::std::include_str!(#dependency); });
            stack.push(path);
            output.extend(expand(fragment, stack, dependencies)?);
            stack.pop();
        } else {
            at_item_boundary = match &token {
                TokenTree::Group(group) => group.delimiter() == Delimiter::Brace,
                TokenTree::Punct(punct) => punct.as_char() == ';',
                _ => false,
            };
            output.extend([token]);
        }
    }
    Ok(output)
}

fn fragment_path(literal: &LitStr) -> syn::Result<PathBuf> {
    let relative = PathBuf::from(literal.value());
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(syn::Error::new(
            literal.span(),
            "grammar include paths must be relative to the crate root",
        ));
    }
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        syn::Error::new(
            literal.span(),
            "cannot resolve a grammar include without CARGO_MANIFEST_DIR",
        )
    })?;
    let root = fs::canonicalize(PathBuf::from(manifest)).map_err(|error| {
        syn::Error::new(
            literal.span(),
            format!("could not read the crate root ({error})"),
        )
    })?;
    let path = fs::canonicalize(root.join(&relative)).map_err(|error| {
        syn::Error::new(
            literal.span(),
            format!(
                "could not find grammar fragment {} ({error})",
                relative.display()
            ),
        )
    })?;
    if !path.starts_with(root) {
        return Err(syn::Error::new(
            literal.span(),
            "grammar include resolves outside the crate root",
        ));
    }
    Ok(path)
}
