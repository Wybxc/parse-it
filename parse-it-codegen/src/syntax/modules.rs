//! Resolve grammar names before templates and recursion are analyzed.

use proc_macro2::{Span, TokenStream};
use quote::format_ident;
use syn::{parse::Parser as _, Attribute, Ident, Token, UseTree, Visibility};

use crate::hash::{HashMap, HashSet};

use super::{
    fragments::Fragments, Atom, CallSyntax, External, Parser, Production, RawParser, Signatures,
};

mod keyword {
    syn::custom_keyword!(grammar);
    syn::custom_keyword!(import);
}

#[derive(Default)]
pub(super) struct GrammarItems {
    pub(super) items: Vec<syn::Item>,
    pub(super) parsers: Vec<Parser>,
    pub(super) externals: Vec<External>,
}

#[derive(Default)]
struct Modules {
    items: Vec<syn::Item>,
    scopes: Vec<Scope>,
    paths: HashMap<Vec<Ident>, usize>,
}

struct Scope {
    path: Vec<Ident>,
    rules: Vec<RawParser>,
    externals: Vec<External>,
    imports: Vec<Import>,
}

struct Import {
    path: Vec<Ident>,
    local: Ident,
}

#[derive(Clone)]
struct Declaration {
    internal: Ident,
    export: bool,
    call: Option<CallSyntax>,
}

type Names = HashMap<Ident, Declaration>;

pub(super) fn read(tokens: TokenStream) -> syn::Result<GrammarItems> {
    let mut modules = Modules::default();
    modules.read_scope(Vec::new(), Fragments::load(tokens)?)?;
    modules.resolve()
}

impl Modules {
    fn read_scope(&mut self, path: Vec<Ident>, fragments: Fragments) -> syn::Result<()> {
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
        });
        self.items.extend(fragments.dependencies);
        for chunk in fragments.chunks {
            let source = chunk.source;
            let parsed = (|input: syn::parse::ParseStream| {
                while !input.is_empty() {
                    if input.peek(keyword::grammar) && input.peek2(Ident) {
                        input.parse::<keyword::grammar>()?;
                        let name = input.parse()?;
                        let nested;
                        syn::braced!(nested in input);
                        let mut child = path.clone();
                        child.push(name);
                        self.read_scope(
                            child,
                            Fragments::nested(
                                nested.parse()?,
                                source.clone(),
                                chunk.stack.clone(),
                            )?,
                        )?;
                    } else if input.peek(keyword::import)
                        && (input.peek2(Ident)
                            || input.peek2(Token![self])
                            || input.peek2(Token![super])
                            || input.peek2(syn::token::Brace)
                            || input.peek2(Token![*]))
                    {
                        input.parse::<keyword::import>()?;
                        let tree: UseTree = input.parse()?;
                        input.parse::<Token![;]>()?;
                        import_tree(tree, &mut Vec::new(), &mut self.scopes[id].imports)?;
                    } else {
                        let fork = input.fork();
                        let attrs = fork.call(Attribute::parse_outer)?;
                        if fork.peek(Token![extern]) && fork.peek2(Ident) {
                            self.scopes[id]
                                .externals
                                .push(External::parse(input, attrs)?);
                        } else if fork.parse::<Visibility>().is_ok()
                            && fork.parse::<Ident>().is_ok()
                            && (fork.peek(Token![->])
                                || fork.peek(syn::token::Paren)
                                || fork.peek(Token![<]))
                        {
                            let mut raw = RawParser::parse(input)?;
                            raw.parser.origin = source
                                .as_ref()
                                .map(|source| source.origin(Some(&raw.parser.name)));
                            self.scopes[id].rules.push(raw);
                        } else if path.is_empty() {
                            self.items.push(input.parse()?);
                        } else {
                            return Err(
                                input.error("place Rust items in the enclosing parser module")
                            );
                        }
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
        let scoped =
            self.scopes.len() > 1 || self.scopes.iter().any(|scope| !scope.imports.is_empty());
        let declarations = self.declare(scoped)?;
        let mut result = GrammarItems {
            items: std::mem::take(&mut self.items),
            ..GrammarItems::default()
        };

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
                    if id != module && !declaration.export {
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
                if scoped {
                    for index in 0..rule.rules.len() {
                        resolve_production(&mut rule.rules[index].production, names, &parameters)
                            .map_err(|error| rule.contextualize(error))?;
                    }
                }
                if !scope.path.is_empty() {
                    let qualified = scope
                        .path
                        .iter()
                        .map(Ident::to_string)
                        .chain([rule.name.to_string()])
                        .collect::<Vec<_>>()
                        .join("::");
                    rule.display_name = Some(syn::LitStr::new(&qualified, rule.name.span()));
                    // Nested visibility is a grammar export. Only entries in the
                    // outer parser scope generate Rust parser types.
                    rule.vis = Visibility::Inherited;
                    rule.name = names[&rule.name].internal.clone();
                }
                result.parsers.push(rule);
            }
            for mut external in scope.externals {
                external.name = names[&external.name].internal.clone();
                result.externals.push(external);
            }
        }
        Ok(result)
    }

    fn declare(&self, scoped: bool) -> syn::Result<Vec<Names>> {
        let mut reserved = HashSet::default();
        for raw in &self.scopes[0].rules {
            reserved.insert(raw.parser.name.clone());
        }
        for external in &self.scopes[0].externals {
            reserved.insert(external.name.clone());
        }
        let mut next = 0_usize;
        self.scopes
            .iter()
            .map(|scope| {
                let mut names = Names::default();
                let rules = scope.rules.iter().map(|raw| {
                    let rule = &raw.parser;
                    (
                        &rule.name,
                        !matches!(rule.vis, Visibility::Inherited),
                        rule.callable(),
                    )
                });
                let externals = scope.externals.iter().map(|rule| (&rule.name, false, None));
                for (name, export, call) in rules.chain(externals) {
                    let internal = if scope.path.is_empty() {
                        name.clone()
                    } else {
                        loop {
                            let candidate = format_ident!(
                                "__ParseItGrammar{}",
                                next,
                                span = name.span().resolved_at(Span::mixed_site())
                            );
                            next += 1;
                            if reserved.insert(candidate.clone()) {
                                break candidate;
                            }
                        }
                    };
                    if names
                        .insert(
                            name.clone(),
                            Declaration {
                                internal,
                                export,
                                call,
                            },
                        )
                        .is_some()
                        && scoped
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

    fn resolve_import<'a>(
        &self,
        declarations: &'a [Names],
        scope: &Scope,
        import: &Import,
    ) -> syn::Result<(usize, &'a Declaration)> {
        let (rule, prefix) = import.path.split_last().expect("imports name a rule");
        let mut relative = prefix;
        let mut path = Vec::new();
        if prefix
            .first()
            .is_some_and(|name| name == "self" || name == "super")
        {
            path = scope.path.clone();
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

fn import_tree(
    tree: UseTree,
    prefix: &mut Vec<Ident>,
    imports: &mut Vec<Import>,
) -> syn::Result<()> {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident);
            import_tree(*path.tree, prefix, imports)?;
            prefix.pop();
        }
        UseTree::Name(name) => {
            let mut path = prefix.clone();
            path.push(name.ident.clone());
            imports.push(Import {
                path,
                local: name.ident,
            });
        }
        UseTree::Rename(rename) => {
            let mut path = prefix.clone();
            path.push(rename.ident);
            imports.push(Import {
                path,
                local: rename.rename,
            });
        }
        UseTree::Group(group) => {
            for child in group.items {
                import_tree(child, prefix, imports)?;
            }
        }
        UseTree::Glob(glob) => {
            return Err(syn::Error::new(
                glob.star_token.span,
                "name the grammar rules to import",
            ))
        }
    }
    Ok(())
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
                format!("Parser `{name}` is not declared or imported in this grammar module"),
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
        Atom::Library(_, args, _) => {
            for body in args {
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
    fn namespace_errors_point_to_the_import_or_missing_name() {
        let cases = [
            (
                quote! { grammar child { Private -> () { 'a' => (), } } import child::Private; },
                "requires a public rule",
            ),
            (
                quote! { grammar child { pub Public -> () { Missing => (), } } Missing -> () { 'a' => (), } },
                "is not declared or imported",
            ),
            (
                quote! { grammar child { pub Public -> () { 'a' => (), } } import child::Public; import child::Public; },
                "duplicate grammar binding",
            ),
        ];
        for (source, expected) in cases {
            let error = read(source).err().expect("the declaration is invalid");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
