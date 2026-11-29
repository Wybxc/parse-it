//! Emit Rust code in authored lexical scopes with a separate parser facade.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Attribute, Ident, Item, Visibility};

use crate::syntax::RustModule;

use super::{
    candidate_function, entry_ident, generated, output_alias, rule_function, runtime_alias,
    Context, Rule,
};

pub(super) struct Surface {
    pub(super) attrs: Vec<Attribute>,
    pub(super) name: Ident,
    pub(super) items: Vec<Item>,
    pub(super) modules: Vec<RustModule>,
    pub(super) runtime_source: TokenStream,
}

pub(super) fn emit(
    mut surface: Surface,
    rules: &[Rule],
    context: &Context,
    prelude: TokenStream,
) -> TokenStream {
    let module = surface.name;
    let spelling = module.to_string();
    let implementation = format_ident!("__parse_it_impl_{}", spelling.trim_start_matches("r#"));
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
    surface.modules[0].items = surface.items;
    let mut imports = TokenStream::new();
    for rule in rules {
        let scope = &surface.modules[rule.scope];
        let path = &scope.path;
        let code = &mut tables[rule.scope];
        let output = &rule.output;
        let alias = output_alias(&rule.name);
        code.code.extend(quote! {
            #[allow(dead_code, non_camel_case_types)]
            pub(crate) type #alias<'src> = #output;
        });
        code.code.extend(rule.emit(context));
        if let Some(name) = &rule.entry_name {
            let vis = &rule.vis;
            let entry = entry_ident(rule.id);
            let source = source_path(&implementation, path);
            code.public
                .extend(quote! { #vis use #source::#entry as #name; });
        }

        let mut functions = vec![
            alias,
            rule_function(rule.id, false),
            rule_function(rule.id, true),
        ];
        if rule.recursion_group.is_some() {
            functions.extend([
                candidate_function(rule.id, false),
                candidate_function(rule.id, true),
            ]);
        }
        let conditions = inherited_conditions(&surface.modules, path);
        imports.extend(quote! {
            #(#conditions)*
            #[allow(unused_imports)]
            pub(super) use super::#(#path::)*{#(#functions),*};
        });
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
        code.public.extend(rust_exports(scope, &implementation));
    }

    let (implementation_body, facade) = render(0, &surface.modules, &tables);
    let attrs = surface.attrs;
    let conditions = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"));
    quote! {
        #(#conditions)*
        #[doc(hidden)]
        #[allow(non_snake_case, unused_parens, clippy::double_parens, clippy::redundant_closure)]
        mod #implementation { #implementation_body }
        #(#attrs)*
        #[allow(unused_imports)]
        mod #module { #facade }
    }
}

#[derive(Default)]
struct ScopeCode {
    code: TokenStream,
    public: TokenStream,
}

fn source_path(implementation: &Ident, path: &[Ident]) -> TokenStream {
    let up = (0..=path.len()).map(|_| quote!(super::));
    quote!(#(#up)*#implementation #(::#path)*)
}

fn inherited_conditions<'a>(modules: &'a [RustModule], path: &'a [Ident]) -> Vec<&'a Attribute> {
    modules
        .iter()
        .filter(|module| path.starts_with(&module.path))
        .flat_map(|module| module.attrs.iter())
        .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
        .collect()
}

fn rust_exports(scope: &RustModule, implementation: &Ident) -> TokenStream {
    let mut exports = TokenStream::new();
    let source = source_path(implementation, &scope.path);
    for item in &scope.items {
        if let Item::Use(item) = item {
            if !matches!(item.vis, Visibility::Inherited) {
                exports.extend(quote!(#item));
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
        exports.extend(quote!(#(#conditions)* #visibility use #source::#name;));
    }
    exports
}

fn render(index: usize, modules: &[RustModule], code: &[ScopeCode]) -> (TokenStream, TokenStream) {
    let module = &modules[index];
    let items = &module.items;
    let local = &code[index].code;
    let mut implementation = quote!(#(#items)* #local);
    let mut facade = code[index].public.clone();
    for (child, scope) in modules.iter().enumerate().filter(|(_, scope)| {
        scope.path.len() == module.path.len() + 1 && scope.path.starts_with(&module.path)
    }) {
        let (body, public) = render(child, modules, code);
        let name = scope.path.last().unwrap();
        let attrs = &scope.attrs;
        let vis = &scope.vis;
        implementation.extend(quote!(#(#attrs)* pub(crate) mod #name { #body }));
        facade.extend(quote!(#(#attrs)* #vis mod #name { #public }));
    }
    (implementation, facade)
}
