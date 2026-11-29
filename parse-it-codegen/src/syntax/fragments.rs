use std::{
    fs,
    path::{Component, Path, PathBuf},
    rc::Rc,
    str::FromStr,
};

use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use syn::{Attribute, Ident, Item, LitStr, Meta};

pub(super) struct Fragments {
    pub(super) chunks: Vec<Chunk>,
    pub(super) dependencies: Vec<Item>,
}

pub(super) struct Chunk {
    pub(super) tokens: TokenStream,
    pub(super) source: Option<Rc<Source>>,
    pub(super) stack: Vec<PathBuf>,
}

pub(super) struct Source {
    path: Rc<str>,
    text: String,
    site: Span,
}

#[derive(Clone, Debug)]
pub(crate) struct Origin {
    path: Rc<str>,
    line_column: Option<(usize, usize)>,
    site: Span,
}

impl Origin {
    pub(crate) fn annotate(&self, error: syn::Error) -> syn::Error {
        let location = if let Some((line, column)) = self.line_column {
            format!("{}:{line}:{column}", self.path)
        } else {
            self.path.to_string()
        };
        syn::Error::new(self.site, format!("{location}: {error}"))
    }
}

impl Source {
    pub(super) fn origin(&self, rule: Option<&syn::Ident>) -> Origin {
        let line_column = rule.and_then(|name| declaration_location(&self.text, &name.to_string()));
        Origin {
            path: self.path.clone(),
            line_column,
            site: self.site,
        }
    }
}

fn declaration_location(source: &str, name: &str) -> Option<(usize, usize)> {
    source.lines().enumerate().find_map(|(line_index, line)| {
        let mut tail = line.trim_start();
        if let Some(rest) = tail.strip_prefix("pub") {
            if rest.starts_with(char::is_whitespace) || rest.starts_with('(') {
                tail = rest.trim_start();
                if tail.starts_with('(') {
                    tail = tail.split_once(')')?.1.trim_start();
                }
            }
        }
        let after = tail.strip_prefix(name)?.trim_start();
        if !after.starts_with("->") && !after.starts_with(['{', '(', '<']) {
            return None;
        }
        Some((
            line_index + 1,
            line[..line.len() - tail.len()].chars().count() + 1,
        ))
    })
}

impl Fragments {
    pub(super) fn load(tokens: TokenStream) -> syn::Result<Self> {
        Self::nested(tokens, None, Vec::new())
    }

    pub(super) fn nested(
        tokens: TokenStream,
        source: Option<Rc<Source>>,
        mut stack: Vec<PathBuf>,
    ) -> syn::Result<Self> {
        let mut fragments = Self {
            chunks: Vec::new(),
            dependencies: Vec::new(),
        };
        fragments.expand(tokens, source, &mut stack)?;
        Ok(fragments)
    }

    /// Resolve a grammar file or leave an ordinary Rust module to rustc.
    pub(super) fn module(
        directory: &Path,
        name: &Ident,
        attrs: &mut Vec<Attribute>,
        mut stack: Vec<PathBuf>,
    ) -> syn::Result<Option<(Self, PathBuf)>> {
        let path_attr = attrs.iter().position(|attr| attr.path().is_ident("path"));
        let relative = if let Some(index) = path_attr {
            let Meta::NameValue(meta) = &attrs[index].meta else {
                return Ok(None);
            };
            let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(literal),
                ..
            }) = &meta.value
            else {
                return Ok(None);
            };
            if !literal.value().ends_with(".pit") {
                return Ok(None);
            }
            let literal = literal.clone();
            attrs.remove(index);
            literal
        } else {
            let root = manifest_root(name.span())?;
            let name_path = directory.join(name.to_string());
            let single = name_path.with_extension("pit");
            let nested = name_path.join("mod.pit");
            let selected = match (root.join(&single).is_file(), root.join(&nested).is_file()) {
                (true, false) => single,
                (false, true) => nested,
                (false, false) => return Ok(None),
                (true, true) => {
                    return Err(syn::Error::new(
                        name.span(),
                        format!(
                            "grammar module `{name}` exists at both {} and {}",
                            single.display(),
                            nested.display(),
                        ),
                    ))
                }
            };
            LitStr::new(&selected.to_string_lossy(), name.span())
        };
        let location = PathBuf::from(relative.value());
        let child_directory = if location.file_name().is_some_and(|name| name == "mod.pit") {
            location
                .parent()
                .expect("a relative file has a parent")
                .into()
        } else {
            location.with_extension("")
        };
        let (path, tokens, source, dependency) = Self::read_file(&relative, &stack)?;
        stack.push(path);
        let mut fragments = Self::nested(tokens, Some(source), stack)?;
        fragments.dependencies.push(dependency);
        Ok(Some((fragments, child_directory)))
    }

    fn read_file(
        relative: &LitStr,
        stack: &[PathBuf],
    ) -> syn::Result<(PathBuf, TokenStream, Rc<Source>, Item)> {
        let path = fragment_path(relative)?;
        if stack.contains(&path) {
            return Err(syn::Error::new(
                relative.span(),
                format!("cyclic grammar include for {}", path.display()),
            ));
        }
        let text = fs::read_to_string(&path).map_err(|error| {
            syn::Error::new(
                relative.span(),
                format!(
                    "could not read grammar fragment {} ({error})",
                    path.display()
                ),
            )
        })?;
        let tokens = TokenStream::from_str(&text).map_err(|error| {
            syn::Error::new(
                relative.span(),
                format!(
                    "invalid tokens in grammar fragment {} ({error})",
                    path.display()
                ),
            )
        })?;
        let dependency = LitStr::new(&path.to_string_lossy(), relative.span());
        let dependency = syn::parse_quote! { const _: &str = ::std::include_str!(#dependency); };
        let source = Rc::new(Source {
            path: relative.value().into(),
            text,
            site: relative.span(),
        });
        Ok((path, tokens, source, dependency))
    }

    fn push(&mut self, tokens: TokenStream, source: Option<Rc<Source>>, stack: &[PathBuf]) {
        if !tokens.is_empty() {
            self.chunks.push(Chunk {
                tokens,
                source,
                stack: stack.to_vec(),
            });
        }
    }

    fn expand(
        &mut self,
        tokens: TokenStream,
        source: Option<Rc<Source>>,
        stack: &mut Vec<PathBuf>,
    ) -> syn::Result<()> {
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
                if !matches!(input.next(), Some(TokenTree::Punct(punct)) if punct.as_char() == ';')
                {
                    return Err(syn::Error::new(
                        group.span(),
                        "expected a semicolon after the grammar include",
                    ));
                }
                let (path, fragment, included, dependency) = Self::read_file(&relative, stack)?;
                self.dependencies.push(dependency);
                self.push(std::mem::take(&mut output), source.clone(), stack);
                stack.push(path);
                self.expand(fragment, Some(included), stack)?;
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
        self.push(output, source, stack);
        Ok(())
    }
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
    let root = manifest_root(literal.span())?;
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

fn manifest_root(span: Span) -> syn::Result<PathBuf> {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        syn::Error::new(
            span,
            "cannot resolve a grammar file without CARGO_MANIFEST_DIR",
        )
    })?;
    fs::canonicalize(manifest)
        .map_err(|error| syn::Error::new(span, format!("could not read the crate root ({error})")))
}
