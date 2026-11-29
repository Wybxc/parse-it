//! Emit Rust code in authored lexical scopes with a separate parser facade.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Attribute, Ident, Item, UseTree, Visibility};

use crate::syntax::RustModule;

use super::{
    candidate_function, entry_ident, external_prefix, generated, output_alias, rule_function,
    runtime_alias, Context, Rule,
};

pub(super) struct Surface {
    pub(super) attrs: Vec<Attribute>,
    pub(super) name: Ident,
    pub(super) modules: Vec<RustModule>,
    pub(super) runtime_source: TokenStream,
}

pub(super) fn emit(
    surface: Surface,
    rules: &[Rule],
    context: &Context,
    prelude: TokenStream,
) -> TokenStream {
    let module = surface.name;
    let spelling = module.to_string();
    let implementation = format_ident!("__parse_it_impl_{}", spelling.trim_start_matches("r#"));
    let facade_name = generated("__parse_it_facade");
    let links = generated("__parse_it_links");
    let runtime = runtime_alias();
    let runtime_source = surface.runtime_source;
    let lexer = &context.lexer;
    let memo = &context.memo_type;
    let environment = generated("__ParseItEnvironment");
    let mut tables = Vec::new();
    for _ in &surface.modules {
        tables.push(ScopeCode::default());
    }
    let link_rules = surface.modules.len() > 1;
    let mut imports = TokenStream::new();
    for rule in rules {
        let scope = &surface.modules[rule.scope];
        let path = &scope.path;
        let code = &mut tables[rule.scope];
        let output = &rule.output;
        let alias = output_alias(&rule.name);
        if link_rules || rule.recursion_group.is_some() {
            let gates = &rule.gates;
            code.code.extend(quote! {
                #(#gates)*
                #[allow(dead_code, non_camel_case_types)]
                pub(crate) type #alias<'src> = #output;
            });
        }
        code.code.extend(rule.emit(context));
        if let Some(name) = &rule.entry_name {
            let vis = facade_visibility(&rule.vis, path.len());
            let entry = entry_ident(rule.id);
            let source = source_path(path);
            code.public
                .extend(quote! { #vis use #source #entry as #name; });
        }

        if link_rules {
            let mut functions = vec![
                alias,
                rule_function(rule.id, false),
                rule_function(rule.id, true),
            ];
            if rule
                .recursion_group
                .is_some_and(|(group, _)| context.recursion_groups[group].len() > 1)
            {
                functions.extend([
                    candidate_function(rule.id, false),
                    candidate_function(rule.id, true),
                ]);
            }
            let conditions = context.gates(rule);
            imports.extend(quote! {
                #(#conditions)*
                #[allow(unused_imports)]
                pub(super) use super::#(#path::)*{#(#functions),*};
            });
        }
    }
    for (index, external) in context.externals.iter().enumerate() {
        let path = &surface.modules[external.scope].path;
        let code = &mut tables[external.scope].code;
        let function = &external.function;
        let first = &function.segments[0].ident;
        if function.leading_colon.is_none()
            && !matches!(first.to_string().as_str(), "self" | "super" | "crate")
        {
            let prefix = external_prefix(super::ExternalId(index));
            code.extend(quote!(#[allow(unused_imports)] use #first as #prefix;));
        }
        if let Some(output) = &external.output {
            let alias = output_alias(&external.name);
            code.extend(quote!(#[allow(dead_code, non_camel_case_types)] pub(crate) type #alias<'src> = #output;));
            let conditions = RustModule::gates(&surface.modules, path);
            imports.extend(quote!(
                #(#conditions)*
                #[allow(unused_imports)]
                pub(super) use super::#(#path::)* #alias;
            ));
        }
    }
    for fragment in context.fragments.take() {
        let path = &surface.modules[fragment.scope].path;
        let conditions = RustModule::gates(&surface.modules, path);
        let name = &fragment.name;
        let gates = &fragment.gates;
        tables[fragment.scope].code.extend(fragment.declaration);
        imports.extend(quote!(
            #(#conditions)*
            #(#gates)*
            #[allow(unused_imports)]
            pub(super) use super::#(#path::)* #name;
        ));
    }
    for scope in &surface.modules {
        let path = &scope.path;
        let conditions = RustModule::gates(&surface.modules, path);
        for alias in &scope.type_links {
            let name = &alias.ident;
            let gates = alias
                .attrs
                .iter()
                .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"));
            imports.extend(quote!(
                #(#conditions)*
                #(#gates)*
                #[allow(unused_imports)]
                pub(super) use super::#(#path::)* #name;
            ));
        }
    }
    tables[0].code.extend(quote! {
        use #runtime_source as #runtime;
        type #lexer = Lexer;
        mod #links { #imports }
        #prelude
    });
    for (index, scope) in surface.modules.iter().enumerate() {
        let path = &scope.path;
        let code = &mut tables[index];
        let up = path
            .iter()
            .map(|_| quote!(super::))
            .collect::<TokenStream>();
        let effect = context
            .environment
            .active()
            .then(|| quote!(#[allow(unused_imports)] use #up #environment;));
        if index == 0 {
            code.code
                .extend(quote!(#[allow(unused_imports)] use self::#links::*;));
        } else {
            code.code.extend(quote! {
                #[allow(unused_imports)]
                use #up{#runtime, #lexer, #memo, #links::*};
                #effect
            });
        }
        rust_exports(scope, code);
    }

    let (implementation_body, facade) = render(0, &surface.modules, &tables);
    let attrs = surface.attrs;
    let conditions = attrs.iter().filter(|attr| {
        attr.path().is_ident("cfg")
            || attr.path().is_ident("cfg_attr")
            || attr.path().is_ident("doc")
    });
    quote! {
        #(#attrs)*
        #[doc(hidden)]
        #[allow(non_snake_case, unused_parens, clippy::double_parens, clippy::redundant_closure)]
        mod #implementation {
            #implementation_body
            #[allow(unused_imports)]
            pub(super) mod #facade_name { #facade }
        }
        #(#conditions)*
        #[allow(unused_imports)]
        use #implementation::#facade_name as #module;
    }
}

#[derive(Default)]
struct ScopeCode {
    code: TokenStream,
    public: TokenStream,
}

fn source_path(path: &[Ident]) -> TokenStream {
    let up = (0..=path.len()).map(|_| quote!(super::));
    let root = up.collect::<TokenStream>();
    let path = path
        .iter()
        .map(|part| quote!(#part::))
        .collect::<TokenStream>();
    // A path ending in `::` can be followed by either an item or a glob.
    quote!(#root #path)
}

pub(super) fn entry_visibility(visibility: &Visibility, depth: usize) -> Visibility {
    if let Visibility::Restricted(restriction) = visibility {
        let path = &restriction.path;
        let inside_root = path.is_ident("self")
            || (path.segments.len() < depth
                && path.segments.iter().all(|part| part.ident == "super"));
        if inside_root && depth != 0 {
            // The facade is a sibling of the authored scopes. Re-exports
            // still enforce the narrower visibility declared in the grammar.
            let root = (0..depth).map(|_| quote!(super));
            return syn::parse_quote!(pub(in #(#root)::*));
        }
    }
    visibility.clone()
}

fn facade_visibility(visibility: &Visibility, depth: usize) -> Visibility {
    if let Visibility::Restricted(restriction) = visibility {
        let path = &restriction.path;
        if path.segments.len() > depth && path.segments.iter().all(|part| part.ident == "super") {
            return syn::parse_quote!(pub(in super::#path));
        }
    }
    visibility.clone()
}

fn rust_exports(scope: &RustModule, code: &mut ScopeCode) {
    let mut next_glob = 0_usize;
    let source = source_path(&scope.path);
    for item in &scope.items {
        if let Item::Use(item) = item {
            if !matches!(item.vis, Visibility::Inherited) {
                let visibility = facade_visibility(&item.vis, scope.path.len());
                let attrs = &item.attrs;
                forward_use(&item.tree, &mut Vec::new(), &mut |binding| {
                    let path = match binding {
                        UseBinding::Name(name) => quote!(#source #name),
                        UseBinding::Glob([]) => quote!(*),
                        UseBinding::Glob(path) => {
                            let alias = format_ident!(
                                "__parse_it_glob_{}",
                                next_glob,
                                span = proc_macro2::Span::mixed_site()
                            );
                            next_glob += 1;
                            let absolute = &item.leading_colon;
                            let conditions = attrs.iter().filter(|attr| {
                                attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr")
                            });
                            code.code.extend(quote!(#(#conditions)* #[allow(unused_imports)] use #absolute #(#path)::* as #alias;));
                            quote!(#source #alias::*)
                        }
                    };
                    code.public
                        .extend(quote!(#(#attrs)* #visibility use #path;));
                });
            }
            continue;
        }
        let (name, visibility, attrs) = match item {
            Item::Const(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Enum(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Fn(item) => (&item.sig.ident, &item.vis, &item.attrs),
            Item::Mod(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Static(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Struct(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Trait(item) => (&item.ident, &item.vis, &item.attrs),
            Item::TraitAlias(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Type(item) => (&item.ident, &item.vis, &item.attrs),
            Item::Union(item) => (&item.ident, &item.vis, &item.attrs),
            _ => continue,
        };
        if matches!(visibility, Visibility::Inherited) {
            continue;
        }
        let conditions = attrs.iter().filter(|attribute| {
            attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr")
        });
        let visibility = facade_visibility(visibility, scope.path.len());
        code.public
            .extend(quote!(#(#conditions)* #visibility use #source #name;));
    }
}

enum UseBinding<'a> {
    Name(&'a Ident),
    Glob(&'a [Ident]),
}

fn forward_use(tree: &UseTree, path: &mut Vec<Ident>, emit: &mut impl FnMut(UseBinding<'_>)) {
    match tree {
        UseTree::Path(branch) => {
            path.push(branch.ident.clone());
            forward_use(&branch.tree, path, emit);
            path.pop();
        }
        UseTree::Group(group) => {
            for tree in &group.items {
                forward_use(tree, path, emit);
            }
        }
        UseTree::Name(name) if name.ident == "self" => {
            if let Some(name) = path.last() {
                emit(UseBinding::Name(name));
            }
        }
        UseTree::Name(name) => emit(UseBinding::Name(&name.ident)),
        UseTree::Rename(rename) if rename.rename != "_" => emit(UseBinding::Name(&rename.rename)),
        UseTree::Rename(_) => {}
        UseTree::Glob(_) => emit(UseBinding::Glob(path)),
    }
}

fn render(index: usize, modules: &[RustModule], code: &[ScopeCode]) -> (TokenStream, TokenStream) {
    let module = &modules[index];
    let items = &module.items;
    let local = &code[index].code;
    let types = &module.type_links;
    let checks = &module.type_checks;
    let mut implementation = quote!(#(#items)* #(#types)* #(#checks)* #local);
    let mut facade = code[index].public.clone();
    for (child, scope) in modules.iter().enumerate().filter(|(_, scope)| {
        scope.path.len() == module.path.len() + 1 && scope.path.starts_with(&module.path)
    }) {
        let (body, public) = render(child, modules, code);
        let name = scope.path.last().unwrap();
        let attrs = &scope.attrs;
        let vis = &scope.vis;
        implementation.extend(quote!(#(#attrs)* pub(crate) mod #name { #body }));
        let vis = facade_visibility(vis, module.path.len());
        facade.extend(quote!(#(#attrs)* #vis mod #name { #public }));
    }
    (implementation, facade)
}
