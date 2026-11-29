//! Resolve grammar names before templates and recursion are analyzed.

use std::path::Path;

use proc_macro2::{Span, TokenStream};
use quote::format_ident;
use syn::{parse::Parser as _, Attribute, Ident, Item, ItemUse, Token, UseTree, Visibility};

use crate::hash::{HashMap, HashSet};

use super::{
    fragments::Fragments, Atom, CallSyntax, External, Parser, Production, RawParser, RustModule,
    Signatures,
};

mod keyword {
    syn::custom_keyword!(grammar);
    syn::custom_keyword!(import);
}

#[derive(Default)]
pub(super) struct GrammarItems {
    pub(super) parsers: Vec<Parser>,
    pub(super) externals: Vec<External>,
    pub(super) modules: Vec<RustModule>,
}

#[derive(Default)]
struct Modules {
    scopes: Vec<Scope>,
    paths: HashMap<Vec<Ident>, usize>,
    modules: Vec<RustModule>,
}

struct Scope {
    path: Vec<Ident>,
    rules: Vec<RawParser>,
    externals: Vec<External>,
    imports: Vec<Import>,
    uses: Vec<ItemUse>,
}

struct Import {
    path: Vec<Ident>,
    local: Ident,
}

#[derive(Clone)]
struct Declaration {
    internal: Ident,
    visibility: Visibility,
    call: Option<CallSyntax>,
}

type Names = HashMap<Ident, Declaration>;

pub(super) fn read(tokens: TokenStream) -> syn::Result<GrammarItems> {
    read_fragments(Fragments::load(tokens)?, Path::new("src"))
}

pub(super) fn read_fragments(fragments: Fragments, directory: &Path) -> syn::Result<GrammarItems> {
    let mut modules = Modules {
        modules: vec![RustModule {
            path: Vec::new(),
            attrs: Vec::new(),
            items: Vec::new(),
            vis: Visibility::Inherited,
        }],
        ..Modules::default()
    };
    modules.read_scope(Vec::new(), fragments, directory)?;
    modules.resolve()
}

impl Modules {
    fn read_scope(
        &mut self,
        path: Vec<Ident>,
        fragments: Fragments,
        directory: &Path,
    ) -> syn::Result<()> {
        let id = self.scopes.len();
        if self.paths.insert(path.clone(), id).is_some() {
            let name = path.last().unwrap();
            return Err(syn::Error::new(
                name.span(),
                format!("duplicate grammar module `{name}`"),
            ));
        }
        self.scopes.push(Scope {
            path: path.clone(),
            rules: Vec::new(),
            externals: Vec::new(),
            imports: Vec::new(),
            uses: Vec::new(),
        });
        self.modules[0].items.extend(fragments.dependencies);
        for chunk in fragments.chunks {
            let source = chunk.source;
            let parsed = (|input: syn::parse::ParseStream| {
                while !input.is_empty() {
                    if input.peek(keyword::grammar) && input.peek2(Ident) {
                        return Err(input.error("use `mod name { ... }` for a grammar module"));
                    }
                    if input.peek(keyword::import)
                        && (input.peek2(Ident)
                            || input.peek2(Token![self])
                            || input.peek2(Token![super]))
                    {
                        return Err(input.error("use `use path::Rule;` to import grammar rules"));
                    }
                    let fork = input.fork();
                    let attrs = fork.call(Attribute::parse_outer)?;
                    if fork.peek(Token![extern]) && fork.peek2(Ident) {
                        let mut external = External::parse(input, attrs)?;
                        external.scope = id;
                        self.scopes[id].externals.push(external);
                    } else if module_declaration(&fork) {
                        let mut attrs = input.call(Attribute::parse_outer)?;
                        let vis: Visibility = input.parse()?;
                        let mod_token = input.parse::<Token![mod]>()?;
                        let name: Ident = input.parse()?;
                        let (fragment, child_directory) = if input.peek(syn::token::Brace) {
                            let nested;
                            syn::braced!(nested in input);
                            let fragment = Fragments::nested(
                                nested.parse()?,
                                source.clone(),
                                chunk.stack.clone(),
                            )?;
                            (fragment, directory.join(name.to_string()))
                        } else {
                            let semi = input.parse::<Token![;]>()?;
                            let Some(module) = Fragments::module(
                                directory,
                                &name,
                                &mut attrs,
                                chunk.stack.clone(),
                            )?
                            else {
                                self.modules[id].items.push(Item::Mod(syn::ItemMod {
                                    attrs,
                                    vis,
                                    unsafety: None,
                                    mod_token,
                                    ident: name,
                                    content: None,
                                    semi: Some(semi),
                                }));
                                continue;
                            };
                            module
                        };
                        let mut child = path.clone();
                        child.push(name);
                        self.modules.push(RustModule {
                            path: child.clone(),
                            vis,
                            attrs,
                            items: Vec::new(),
                        });
                        self.read_scope(child, fragment, &child_directory)?;
                    } else if use_declaration(&fork) {
                        self.scopes[id].uses.push(input.parse()?);
                    } else if fork.parse::<Visibility>().is_ok()
                        && fork.parse::<Ident>().is_ok()
                        && (fork.peek(Token![->])
                            || fork.peek(syn::token::Paren)
                            || fork.peek(syn::token::Brace)
                            || fork.peek(Token![<]))
                    {
                        let mut raw = RawParser::parse(input)?;
                        raw.parser.origin = source
                            .as_ref()
                            .map(|source| source.origin(Some(&raw.parser.name)));
                        self.scopes[id].rules.push(raw);
                    } else {
                        self.modules[id].items.push(input.parse()?);
                    }
                }
                Ok(())
            })
            .parse2(chunk.tokens);
            parsed.map_err(|error| match &source {
                Some(source) => source.origin(None).annotate(error),
                None => error,
            })?;
        }
        Ok(())
    }

    fn resolve(mut self) -> syn::Result<GrammarItems> {
        let declarations = self.declare()?;
        for id in 0..self.scopes.len() {
            for item in std::mem::take(&mut self.scopes[id].uses) {
                self.classify_use(id, &declarations, item)?;
            }
        }
        let mut result = GrammarItems::default();

        // Resolve all imports before parsing any rule bodies. A call can therefore
        // refer to a template or parameterized rule declared in another namespace.
        let visible = self
            .scopes
            .iter()
            .enumerate()
            .map(|(id, scope)| {
                let mut names = declarations[id].clone();
                for import in &scope.imports {
                    let (module, declaration) =
                        self.resolve_import(&declarations, scope, import)?;
                    if (id != module && !self.can_see_rule(id, module, &declaration.visibility))
                        || !self.can_see_module(id, module)
                    {
                        return Err(syn::Error::new(
                            import.local.span(),
                            "a grammar import requires a public rule",
                        ));
                    }
                    if names
                        .insert(import.local.clone(), declaration.clone())
                        .is_some()
                    {
                        return Err(syn::Error::new(
                            import.local.span(),
                            format!("duplicate grammar binding `{}`", import.local),
                        ));
                    }
                }
                Ok(names)
            })
            .collect::<syn::Result<Vec<_>>>()?;

        for (id, scope) in self.scopes.into_iter().enumerate() {
            let names = &visible[id];
            for raw in scope.rules {
                let parameters: HashSet<_> = raw
                    .parser
                    .template
                    .iter()
                    .flat_map(|template| template.arguments.iter().map(|arg| arg.name.clone()))
                    .collect();
                let signatures: Signatures = names
                    .iter()
                    .filter(|(name, _)| !parameters.contains(*name))
                    .filter_map(|(name, declaration)| {
                        declaration.call.map(|call| (name.clone(), call))
                    })
                    .collect();
                let mut rule = raw.finish(&signatures)?;
                rule.scope = id;
                if !matches!(rule.vis, Visibility::Inherited) {
                    rule.entry_name = Some(rule.name.clone());
                }
                for index in 0..rule.rules.len() {
                    resolve_production(&mut rule.rules[index].production, names, &parameters)
                        .map_err(|error| rule.contextualize(error))?;
                }
                let qualified = scope
                    .path
                    .iter()
                    .map(Ident::to_string)
                    .chain([rule.name.to_string()])
                    .collect::<Vec<_>>()
                    .join("::");
                rule.display_name = Some(syn::LitStr::new(&qualified, rule.name.span()));
                rule.name = names[&rule.name].internal.clone();
                result.parsers.push(rule);
            }
            for mut external in scope.externals {
                external.name = names[&external.name].internal.clone();
                result.externals.push(external);
            }
        }
        result.modules = self.modules;
        Ok(result)
    }

    fn classify_use(
        &mut self,
        id: usize,
        declarations: &[Names],
        mut item: ItemUse,
    ) -> syn::Result<()> {
        if item.leading_colon.is_some() {
            self.modules[id].items.push(Item::Use(item));
            return Ok(());
        }
        let tree = split_use(item.tree.clone(), &mut Vec::new(), &mut |path, local| {
            if path.len() <= 1 || path.last().is_some_and(|name| name == "self") {
                return Ok(false);
            }
            let import = Import {
                path: path.to_vec(),
                local,
            };
            let Ok((target, _)) = self.resolve_import(declarations, &self.scopes[id], &import)
            else {
                return Ok(false);
            };
            if self.modules[target].items.iter().any(|item| {
                rust_binding(item, path.last().unwrap())
                    && self.can_see_rule(
                        id,
                        target,
                        rust_item_visibility(item).unwrap_or(&Visibility::Inherited),
                    )
            }) {
                return Err(syn::Error::new(import.local.span(),
                    "ambiguous use of a Rust name and a grammar rule; give the Rust item or grammar rule a distinct name"));
            }
            if !matches!(item.vis, Visibility::Inherited) || !item.attrs.is_empty() {
                return Err(syn::Error::new(
                    import.local.span(),
                    "attributes and visibility on grammar imports belong on the declaration",
                ));
            }
            self.scopes[id].imports.push(import);
            Ok(true)
        })?;
        if let Some(tree) = tree {
            item.tree = tree;
            self.modules[id].items.push(Item::Use(item));
        }
        Ok(())
    }

    fn declare(&self) -> syn::Result<Vec<Names>> {
        let mut next = 0_usize;
        self.scopes
            .iter()
            .map(|scope| {
                let mut names = Names::default();
                let rules = scope.rules.iter().map(|raw| {
                    let rule = &raw.parser;
                    (&rule.name, rule.vis.clone(), rule.callable())
                });
                let externals = scope
                    .externals
                    .iter()
                    .map(|rule| (&rule.name, Visibility::Inherited, None));
                for (name, visibility, call) in rules.chain(externals) {
                    let internal = format_ident!(
                        "__ParseItGrammar{}",
                        next,
                        span = name.span().resolved_at(Span::mixed_site())
                    );
                    next += 1;
                    if names
                        .insert(
                            name.clone(),
                            Declaration {
                                internal,
                                visibility,
                                call,
                            },
                        )
                        .is_some()
                    {
                        return Err(syn::Error::new(
                            name.span(),
                            format!("duplicate parser `{name}`"),
                        ));
                    }
                }
                Ok(names)
            })
            .collect()
    }

    fn can_see_rule(&self, caller: usize, target: usize, visibility: &Visibility) -> bool {
        let origin = &self.scopes[caller].path;
        let target = &self.scopes[target];
        visible_from(visibility, &target.path, origin)
    }

    fn can_see_module(&self, caller: usize, target: usize) -> bool {
        let caller = &self.scopes[caller].path;
        let path = &self.modules[target].path;
        self.modules
            .iter()
            .filter(|module| !module.path.is_empty() && path.starts_with(&module.path))
            .all(|module| visible_from(&module.vis, &module.path[..module.path.len() - 1], caller))
    }

    fn resolve_import<'a>(
        &self,
        declarations: &'a [Names],
        scope: &Scope,
        import: &Import,
    ) -> syn::Result<(usize, &'a Declaration)> {
        let (rule, prefix) = import.path.split_last().expect("imports name a rule");
        let mut relative = prefix;
        let mut path = scope.path.clone();
        if prefix
            .first()
            .is_some_and(|name| name == "self" || name == "super")
        {
            if prefix[0] == "self" {
                relative = &prefix[1..];
            } else {
                while let Some((name, rest)) = relative.split_first() {
                    if name != "super" {
                        break;
                    }
                    if path.pop().is_none() {
                        return Err(syn::Error::new(
                            name.span(),
                            "grammar import goes above the root module",
                        ));
                    }
                    relative = rest;
                }
            }
        }
        path.extend_from_slice(relative);
        let module = self.paths.get(&path).ok_or_else(|| {
            syn::Error::new(
                rule.span(),
                format!(
                    "unknown grammar module `{}`",
                    path.iter()
                        .map(Ident::to_string)
                        .collect::<Vec<_>>()
                        .join("::")
                ),
            )
        })?;
        let declaration = declarations[*module].get(rule).ok_or_else(|| {
            syn::Error::new(
                rule.span(),
                format!("grammar module does not declare `{rule}`"),
            )
        })?;
        Ok((*module, declaration))
    }
}

fn module_declaration(input: syn::parse::ParseStream) -> bool {
    let fork = input.fork();
    fork.parse::<Visibility>().is_ok()
        && fork.parse::<Token![mod]>().is_ok()
        && fork.parse::<Ident>().is_ok()
        && (fork.peek(syn::token::Brace) || fork.peek(Token![;]))
}

fn use_declaration(input: syn::parse::ParseStream) -> bool {
    let fork = input.fork();
    fork.parse::<Visibility>().is_ok() && fork.peek(Token![use])
}

fn split_use(
    tree: UseTree,
    path: &mut Vec<Ident>,
    grammar: &mut impl FnMut(&[Ident], Ident) -> syn::Result<bool>,
) -> syn::Result<Option<UseTree>> {
    match tree {
        UseTree::Path(mut branch) => {
            path.push(branch.ident.clone());
            let sub = split_use(*branch.tree, path, grammar)?;
            path.pop();
            if let Some(tree) = sub {
                branch.tree = Box::new(tree);
                Ok(Some(UseTree::Path(branch)))
            } else {
                Ok(None)
            }
        }
        UseTree::Group(mut group) => {
            group.items = group
                .items
                .into_iter()
                .map(|tree| split_use(tree, path, grammar))
                .collect::<syn::Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect();
            Ok((!group.items.is_empty()).then_some(UseTree::Group(group)))
        }
        UseTree::Glob(_) => Ok(Some(tree)),
        leaf => {
            let (target, local) = match &leaf {
                UseTree::Name(name) => (&name.ident, &name.ident),
                UseTree::Rename(rename) => (&rename.ident, &rename.rename),
                _ => unreachable!(),
            };
            path.push(target.clone());
            let used = grammar(path, local.clone())?;
            path.pop();
            Ok((!used).then_some(leaf))
        }
    }
}

fn visible_from(visibility: &Visibility, defining: &[Ident], caller: &[Ident]) -> bool {
    match visibility {
        Visibility::Public(_) => true,
        Visibility::Inherited => caller.starts_with(defining),
        Visibility::Restricted(restriction) => {
            let mut bound = defining.to_vec();
            for (index, segment) in restriction.path.segments.iter().enumerate() {
                match segment.ident.to_string().as_str() {
                    "crate" if index == 0 => bound.clear(),
                    "self" if index == 0 => {}
                    "super" => {
                        bound.pop();
                    }
                    _ => bound.push(segment.ident.clone()),
                }
            }
            caller.starts_with(&bound)
        }
    }
}

fn rust_item_visibility(item: &Item) -> Option<&Visibility> {
    use Item::*;
    Some(match item {
        Const(item) => &item.vis,
        Enum(item) => &item.vis,
        Fn(item) => &item.vis,
        Mod(item) => &item.vis,
        Static(item) => &item.vis,
        Struct(item) => &item.vis,
        Trait(item) => &item.vis,
        TraitAlias(item) => &item.vis,
        Type(item) => &item.vis,
        Union(item) => &item.vis,
        Use(item) => &item.vis,
        _ => return None,
    })
}

fn rust_binding(item: &Item, name: &Ident) -> bool {
    use Item::*;
    match item {
        Const(item) => item.ident == *name,
        Enum(item) => item.ident == *name,
        Fn(item) => item.sig.ident == *name,
        Mod(item) => item.ident == *name,
        Static(item) => item.ident == *name,
        Struct(item) => item.ident == *name,
        Trait(item) => item.ident == *name,
        TraitAlias(item) => item.ident == *name,
        Type(item) => item.ident == *name,
        Union(item) => item.ident == *name,
        Use(item) => {
            fn contains(tree: &UseTree, name: &Ident) -> bool {
                match tree {
                    UseTree::Path(path) => contains(&path.tree, name),
                    UseTree::Name(bound) => bound.ident == *name,
                    UseTree::Rename(bound) => bound.rename == *name,
                    UseTree::Group(group) => group.items.iter().any(|tree| contains(tree, name)),
                    UseTree::Glob(_) => false,
                }
            }
            contains(&item.tree, name)
        }
        _ => false,
    }
}

fn resolve_production(
    production: &mut Production,
    names: &Names,
    parameters: &HashSet<Ident>,
) -> syn::Result<()> {
    resolve_atom(&mut production.parts.0.part, names, parameters)?;
    for part in &mut production.parts.1 {
        resolve_atom(&mut part.part, names, parameters)?;
    }
    Ok(())
}

fn resolve_atom(atom: &mut Atom, names: &Names, parameters: &HashSet<Ident>) -> syn::Result<()> {
    let resolve = |name: &mut Ident| -> syn::Result<()> {
        if parameters.contains(name) {
            return Ok(());
        }
        let declaration = names.get(name).ok_or_else(|| {
            syn::Error::new(
                name.span(),
                format!("Parser `{name}` not found in this grammar module"),
            )
        })?;
        *name = declaration.internal.clone();
        Ok(())
    };
    match atom {
        Atom::NonTerminal(name) | Atom::ValueCall(name, _) => resolve(name)?,
        Atom::TemplateCall(name, _, arguments) => {
            resolve(name)?;
            for body in arguments {
                resolve_production(body, names, parameters)?;
            }
        }
        Atom::Sub(body) | Atom::SpanCapture(body, ..) => {
            resolve_production(body, names, parameters)?
        }
        Atom::Choice(first, rest) => {
            resolve_production(first, names, parameters)?;
            for branch in rest {
                resolve_production(branch, names, parameters)?;
            }
        }
        Atom::List { args, .. } => {
            for body in args.iter_mut() {
                resolve_production(body, names, parameters)?;
            }
        }
        Atom::Repeat(body)
        | Atom::Repeat1(body)
        | Atom::Optional(body)
        | Atom::Bounded(body, ..)
        | Atom::LookAhead(body)
        | Atom::LookAheadNot(body) => resolve_atom(body, names, parameters)?,
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::*;

    #[test]
    fn nested_grammar_includes_share_the_enclosing_file_cycle_check() {
        let error = read(quote! { include!("tests/fixtures/nested-cycle.pit"); })
            .err()
            .expect("cyclic nested fragment");
        assert!(error.to_string().contains("cyclic grammar include"));
    }

    #[test]
    fn imports_diagnose_private_rules_and_ambiguous_exports() {
        let private = read(quote! {
            mod child { Hidden { @'a' => self, } }
            use child::Hidden;
        })
        .err()
        .unwrap();
        assert!(private.to_string().contains("requires a public rule"));

        let ambiguous = read(quote! {
            mod child {
                pub struct Entry;
                pub Entry -> () { 'a' => (), }
            }
            use child::Entry;
        })
        .err()
        .unwrap();
        assert!(ambiguous.to_string().contains("ambiguous use"));
    }

    #[test]
    fn development_only_spellings_report_their_current_replacements() {
        let cases = [
            (quote! { grammar child {} }, "use `mod name { ... }`"),
            (quote! { import child::Item; }, "use `use path::Rule;`"),
            (
                quote! { Take<Item> -> Output<Item> { Item => self, } },
                "use Item::Output",
            ),
        ];
        for (source, replacement) in cases {
            let error = read(source).err().expect("old spellings are rejected");
            assert!(error.to_string().contains(replacement), "{error}");
        }
        assert!(read(quote! {
            struct Output<T>(T);
            Rule -> Output<char> { @'a' => Output(self), }
        })
        .is_ok());
    }

    #[test]
    fn namespace_errors_point_to_the_import_or_missing_name() {
        let cases = [
            (
                quote! { mod child { Private -> () { 'a' => (), } } use child::Private; },
                "requires a public rule",
            ),
            (
                quote! { mod child { pub Public -> () { Missing => (), } } Missing -> () { 'a' => (), } },
                "not found in this grammar module",
            ),
            (
                quote! { mod child { pub Public -> () { 'a' => (), } } use child::Public; use child::Public; },
                "duplicate grammar binding",
            ),
        ];
        for (source, expected) in cases {
            let error = read(source).err().expect("the declaration is invalid");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
