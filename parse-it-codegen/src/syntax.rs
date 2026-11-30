mod fragments;
mod modules;
#[cfg(test)]
mod mutation_tests;

use std::{path::Path, rc::Rc};

use crate::hash::HashMap;

use syn::{
    parse::{discouraged::Speculative, Parser as _},
    punctuated::Punctuated,
    Attribute, Token,
};

#[derive(Debug)]
pub struct ParseIt {
    pub mods: Vec<Mod>,
}

impl syn::parse::Parse for ParseIt {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut mods = vec![];
        while !input.is_empty() {
            let mut attrs = input.call(syn::Attribute::parse_outer)?;

            input.parse::<Token![mod]>()?;
            let mod_name = input.parse::<syn::Ident>()?;

            #[derive(Clone, Copy, PartialEq, Eq)]
            enum ModType {
                Parser,
                Lexer,
            }
            let mut mod_types = vec![];
            attrs.retain(|attr| {
                if attr.path().is_ident("parser") {
                    mod_types.push(ModType::Parser);
                    return false;
                } else if attr.path().is_ident("lexer") {
                    mod_types.push(ModType::Lexer);
                    return false;
                }
                true
            });
            let mod_type = if mod_types.is_empty() {
                return Err(syn::Error::new_spanned(
                    mod_name,
                    "module must be marked as parser or lexer",
                ));
            } else if mod_types.len() == 1 {
                mod_types[0]
            } else {
                return Err(syn::Error::new_spanned(
                    mod_name,
                    "module can only be marked as parser or lexer, not both",
                ));
            };
            match mod_type {
                ModType::Parser => {
                    let grammar = if input.peek(Token![;]) {
                        input.parse::<Token![;]>()?;
                        let (fragments, directory) = fragments::Fragments::module(
                            Path::new("src"),
                            &mod_name,
                            &mut attrs,
                            Vec::new(),
                        )?
                        .ok_or_else(|| {
                            syn::Error::new(
                                mod_name.span(),
                                "could not find a .pit parser module; use a crate-relative #[path]",
                            )
                        })?;
                        modules::read_fragments(fragments, &directory)?
                    } else {
                        let content;
                        syn::braced!(content in input);
                        modules::read(content.parse()?)?
                    };
                    let parser_mod = ParserMod::from_items(attrs, mod_name, grammar)?;
                    mods.push(Mod::Parser(parser_mod));
                }
                ModType::Lexer => {
                    let content;
                    syn::braced!(content in input);
                    let lexer_mod = LexerMod::parse(attrs, mod_name, &content)?;
                    mods.push(Mod::Lexer(lexer_mod));
                }
            }
        }
        Ok(Self { mods })
    }
}

#[derive(Debug)]
pub enum Mod {
    Parser(ParserMod),
    Lexer(LexerMod),
}

#[derive(Debug, Default, Clone, Copy)]
pub enum LintLevel {
    Allow,
    #[default]
    Warn,
    Deny,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LintOverrides {
    pub shadowed_alternative: Option<LintLevel>,
    pub unused_rule: Option<LintLevel>,
    pub unused_capture: Option<LintLevel>,
    pub unreachable_lexer_rule: Option<LintLevel>,
}

impl LintOverrides {
    fn parse(&mut self, attr: Attribute) -> syn::Result<Option<Attribute>> {
        let path = attr.path();
        let level = if path.is_ident("allow") {
            LintLevel::Allow
        } else if path.is_ident("warn") {
            LintLevel::Warn
        } else if path.is_ident("deny") || path.is_ident("forbid") {
            LintLevel::Deny
        } else {
            return Ok(Some(attr));
        };
        let list = attr.parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)?;
        let mut remaining = Vec::new();
        let mut has_grammar_lints = false;
        for lint in list {
            let Some(name) = lint.path().get_ident() else {
                remaining.push(lint);
                continue;
            };
            let target = match name.to_string().as_str() {
                "shadowed_alternative" => &mut self.shadowed_alternative,
                "unused_rule" => &mut self.unused_rule,
                "unused_capture" => &mut self.unused_capture,
                "unreachable_lexer_rule" => &mut self.unreachable_lexer_rule,
                _ => {
                    remaining.push(lint);
                    continue;
                }
            };
            if !matches!(lint, syn::Meta::Path(_)) {
                return Err(syn::Error::new_spanned(
                    lint,
                    "expected a grammar lint name",
                ));
            }
            *target = Some(level);
            has_grammar_lints = true;
        }
        if !has_grammar_lints {
            Ok(Some(attr))
        } else if remaining.is_empty() {
            Ok(None)
        } else {
            Ok(Some(syn::parse_quote!(#[#path(#(#remaining),*)])))
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LexerBackend {
    #[default]
    Auto,
    Nfa,
    Embedded,
}

#[derive(Debug)]
pub struct ModuleConfig {
    pub crate_name: Option<syn::Path>,
    pub parse_macros: Rc<Vec<syn::Path>>,
    pub debug: bool,
    pub optimize: bool,
    pub lints: LintLevel,
    pub lint_overrides: LintOverrides,
    pub longest_match: bool,
    pub lexer_backend: LexerBackend,
    pub replay_lexer: Option<bool>,
    pub defer_actions: bool,
    pub(crate) defer_recursive_only: bool,
}

impl Default for ModuleConfig {
    fn default() -> Self {
        Self {
            crate_name: None,
            parse_macros: Rc::new(vec![
                syn::parse_quote! { print },
                syn::parse_quote! { println },
                syn::parse_quote! { eprint },
                syn::parse_quote! { eprintln },
                syn::parse_quote! { format },
                syn::parse_quote! { dbg },
            ]),
            debug: false,
            optimize: true,
            lints: LintLevel::default(),
            lint_overrides: LintOverrides::default(),
            longest_match: true,
            lexer_backend: LexerBackend::Auto,
            replay_lexer: None,
            defer_actions: false,
            defer_recursive_only: false,
        }
    }
}

impl ModuleConfig {
    fn parse(attrs: Vec<Attribute>) -> syn::Result<(Self, Vec<Attribute>)> {
        let mut config = Self::default();
        let mut common_attrs = vec![];
        for attr in attrs {
            if attr.path().is_ident("parse_it") {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("crate") {
                        let value = meta.value()?;
                        let value = value.parse::<syn::LitStr>()?;
                        config.crate_name = Some(value.parse().map_err(|_| {
                            syn::Error::new_spanned(value, "expected a valid path")
                        })?);
                    } else if meta.path.is_ident("parse_macros") {
                        let value = meta.value()?;
                        let value = value.parse::<syn::LitStr>()?;
                        config.parse_macros = Rc::new(
                            value
                                .parse_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                                .map_err(|_| {
                                    syn::Error::new_spanned(
                                        value,
                                        "expected a list of paths separated by commas",
                                    )
                                })?
                                .into_iter()
                                .collect(),
                        );
                    } else if meta.path.is_ident("debug") {
                        let value = meta.value()?;
                        let value = value.parse::<syn::LitBool>()?;
                        config.debug = value.value;
                    } else if meta.path.is_ident("optimize") {
                        config.optimize = meta.value()?.parse::<syn::LitBool>()?.value;
                    } else if meta.path.is_ident("defer_actions") {
                        let value = meta.value()?;
                        config.defer_recursive_only = if value.peek(syn::LitStr) {
                            let mode = value.parse::<syn::LitStr>()?;
                            if mode.value() != "auto" {
                                return Err(syn::Error::new_spanned(
                                    mode,
                                    "expected true, false, or \"auto\"",
                                ));
                            }
                            config.defer_actions = true;
                            true
                        } else {
                            config.defer_actions = value.parse::<syn::LitBool>()?.value;
                            false
                        };
                    } else if meta.path.is_ident("replay_lexer") {
                        config.replay_lexer = Some(meta.value()?.parse::<syn::LitBool>()?.value);
                    } else if meta.path.is_ident("lexer_backend") {
                        let value = meta.value()?.parse::<syn::LitStr>()?;
                        config.lexer_backend = match value.value().as_str() {
                            "auto" => LexerBackend::Auto,
                            "nfa" => LexerBackend::Nfa,
                            "embedded" => LexerBackend::Embedded,
                            _ => {
                                return Err(syn::Error::new_spanned(
                                    value,
                                    "expected 'auto', 'nfa', or 'embedded'",
                                ))
                            }
                        };
                    } else if meta.path.is_ident("lexer_match") {
                        let value = meta.value()?.parse::<syn::LitStr>()?;
                        config.longest_match = match value.value().as_str() {
                            "longest" => true,
                            "ordered" => false,
                            _ => {
                                return Err(syn::Error::new_spanned(
                                    value,
                                    "expected longest or ordered",
                                ))
                            }
                        };
                    } else if meta.path.is_ident("lints") {
                        let value = meta.value()?.parse::<syn::LitStr>()?;
                        config.lints = match value.value().as_str() {
                            "allow" => LintLevel::Allow,
                            "warn" => LintLevel::Warn,
                            "deny" => LintLevel::Deny,
                            _ => {
                                return Err(syn::Error::new_spanned(
                                    value,
                                    "expected \"allow\", \"warn\", or \"deny\"",
                                ))
                            }
                        };
                    } else {
                        return Err(meta.error("unknown parse_it option"));
                    }
                    Ok(())
                })?;
            } else if let Some(attr) = config.lint_overrides.parse(attr)? {
                common_attrs.push(attr);
            }
        }
        Ok((config, common_attrs))
    }
}

#[derive(Debug)]
pub(crate) struct RustModule {
    pub(crate) path: Vec<syn::Ident>,
    pub(crate) vis: syn::Visibility,
    pub(crate) attrs: Vec<syn::Attribute>,
    pub(crate) items: Vec<syn::Item>,
    pub(crate) type_links: Vec<syn::ItemType>,
    pub(crate) type_checks: Vec<syn::ItemFn>,
}

impl RustModule {
    pub(crate) fn gates<'a>(modules: &'a [Self], path: &[syn::Ident]) -> Vec<&'a Attribute> {
        modules
            .iter()
            .filter(|module| path.starts_with(&module.path))
            .flat_map(|module| &module.attrs)
            .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
            .collect()
    }
}

#[derive(Debug)]
pub struct ParserMod {
    pub attrs: Vec<syn::Attribute>,
    pub mod_name: syn::Ident,
    /// Rust items declared in the root grammar scope.
    pub items: Vec<syn::Item>,
    pub parsers: Vec<Parser>,
    pub externals: Vec<External>,
    pub config: ModuleConfig,
    pub(crate) modules: Vec<RustModule>,
}

impl ParserMod {
    fn from_items(
        attrs: Vec<Attribute>,
        mod_name: syn::Ident,
        grammar: modules::GrammarItems,
    ) -> syn::Result<Self> {
        let (config, common_attrs) = ModuleConfig::parse(attrs)?;

        let modules::GrammarItems {
            parsers,
            externals,
            mut modules,
        } = grammar;
        let items = std::mem::take(&mut modules[0].items);
        Ok(Self {
            attrs: common_attrs,
            mod_name,
            items,
            parsers,
            externals,
            config,
            modules,
        })
    }
}

#[derive(Debug)]
pub struct External {
    pub name: syn::Ident,
    pub function: syn::Path,
    pub output: Option<syn::Type>,
    pub consumes: bool,
    pub(crate) scope: usize,
}

impl External {
    fn parse(input: syn::parse::ParseStream, attrs: Vec<Attribute>) -> syn::Result<Self> {
        let mut consumes = false;
        for attr in attrs {
            if attr.path().is_ident("consumes_input")
                && matches!(attr.meta, syn::Meta::Path(_))
                && !consumes
            {
                consumes = true;
            } else {
                return Err(syn::Error::new_spanned(
                    attr,
                    "expected at most one #[consumes_input] attribute",
                ));
            }
        }
        input.call(Attribute::parse_outer)?;
        input.parse::<Token![extern]>()?;
        let keyword = input.parse::<syn::Ident>()?;
        if keyword != "parser" {
            return Err(syn::Error::new(keyword.span(), "expected extern parser"));
        }
        let name = input.parse()?;
        let output = if input.parse::<Option<Token![->]>>()?.is_some() {
            Some(input.parse()?)
        } else {
            None
        };
        input.parse::<Token![=]>()?;
        let function = input.parse()?;
        input.parse::<Token![;]>()?;
        Ok(Self {
            name,
            function,
            output,
            consumes,
            scope: 0,
        })
    }
}

/// ```text
/// Parser ::= Recovery? Vis Name '->' Type '{' Rule* '}'
/// ```
#[derive(Debug, Clone)]
pub struct Parser {
    pub vis: syn::Visibility,
    pub name: syn::Ident,
    pub parameters: Vec<Parameter>,
    pub template: Option<Template>,
    pub ty: syn::Type,
    pub rules: Vec<Rule>,
    pub recovery: Option<Recovery>,
    pub label: Option<syn::LitStr>,
    pub lints: LintOverrides,
    pub(crate) origin: Option<fragments::Origin>,
    pub(crate) display_name: Option<syn::LitStr>,
    pub(crate) scope: usize,
    pub(crate) entry_name: Option<syn::Ident>,
    pub(crate) gates: Vec<Attribute>,
}

impl Parser {
    fn callable(&self) -> Option<CallSyntax> {
        if let Some(template) = &self.template {
            Some(CallSyntax::Template(template.arguments.len()))
        } else if !self.parameters.is_empty() {
            Some(CallSyntax::Value(self.parameters.len()))
        } else {
            None
        }
    }

    pub(crate) fn display_name(&self) -> syn::LitStr {
        self.display_name
            .clone()
            .unwrap_or_else(|| syn::LitStr::new(&self.name.to_string(), self.name.span()))
    }

    pub(crate) fn contextualize(&self, error: syn::Error) -> syn::Error {
        match &self.origin {
            Some(origin) => origin.annotate(error),
            None => error,
        }
    }

    pub(crate) fn compile_error(&self, error: syn::Error) -> proc_macro2::TokenStream {
        self.contextualize(error).to_compile_error()
    }
}

type Signatures = HashMap<syn::Ident, CallSyntax>;

#[derive(Clone, Copy)]
enum CallSyntax {
    Value(usize),
    Template(usize),
}

#[derive(Debug, Clone)]
pub struct Template {
    pub types: Vec<syn::Ident>,
    pub arguments: Vec<Parameter>,
    projected: bool,
}

impl Template {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        input.parse::<Token![<]>()?;
        let mut types = Vec::new();
        let mut arguments = Vec::new();
        let mut projected = false;
        if !input.peek2(Token![:]) {
            let mut names = vec![input.parse::<syn::Ident>()?];
            while input.parse::<Option<Token![,]>>()?.is_some() && !input.peek(Token![>]) {
                names.push(input.parse()?);
            }
            if input.peek(Token![>]) {
                projected = true;
                arguments.extend(names.into_iter().map(|name| Parameter {
                    name,
                    ty: syn::parse_quote!(_),
                }));
            } else {
                input.parse::<Token![;]>()?;
                types = names;
            }
        }
        if !projected {
            while !input.peek(Token![>]) {
                arguments.push(input.parse::<Parameter>()?);
                if !input.peek(Token![>]) {
                    input.parse::<Token![,]>()?;
                }
            }
        }
        input.parse::<Token![>]>()?;
        if arguments.is_empty() {
            return Err(input.error("a grammar template needs at least one grammar parameter"));
        }
        let mut names = crate::hash::HashSet::default();
        for name in types.iter().chain(arguments.iter().map(|arg| &arg.name)) {
            if !names.insert(name) {
                return Err(syn::Error::new(name.span(), "duplicate template parameter"));
            }
        }
        Ok(Self {
            types,
            arguments,
            projected,
        })
    }

    pub(crate) fn type_parameter_name(&self, parameter: &syn::Ident) -> String {
        if self.projected {
            for argument in &self.arguments {
                if matches!(&argument.ty, syn::Type::Path(path) if path.path.is_ident(parameter)) {
                    return format!("{}::Output", argument.name);
                }
            }
        }
        parameter.to_string()
    }

    fn project_output(&mut self, output: &mut syn::Type) {
        use syn::visit_mut::VisitMut;

        struct Projections<'a> {
            arguments: &'a mut [Parameter],
            generated: Vec<syn::Ident>,
        }

        impl VisitMut for Projections<'_> {
            fn visit_type_mut(&mut self, ty: &mut syn::Type) {
                let syn::Type::Path(path) = ty else {
                    syn::visit_mut::visit_type_mut(self, ty);
                    return;
                };
                let segments = &path.path.segments;
                if path.qself.is_some() || path.path.leading_colon.is_some() {
                    syn::visit_mut::visit_type_mut(self, ty);
                    return;
                }
                let name = if segments.len() == 2
                    && segments[1].ident == "Output"
                    && segments.iter().all(|segment| segment.arguments.is_empty())
                {
                    Some(&segments[0].ident)
                } else {
                    None
                };
                if let Some((index, parameter)) = name.and_then(|name| {
                    self.arguments
                        .iter_mut()
                        .enumerate()
                        .find(|(_, parameter)| &parameter.name == name)
                }) {
                    if matches!(parameter.ty, syn::Type::Infer(_)) {
                        let placeholder = quote::format_ident!(
                            "__ParseItOutput{}",
                            index,
                            span = parameter.name.span()
                        );
                        parameter.ty = syn::parse_quote!(#placeholder);
                        self.generated.push(placeholder);
                    }
                    *ty = parameter.ty.clone();
                } else {
                    syn::visit_mut::visit_type_mut(self, ty);
                }
            }
        }

        let mut projections = Projections {
            arguments: &mut self.arguments,
            generated: Vec::new(),
        };
        projections.visit_type_mut(output);
        self.types
            .extend(projections.arguments.iter().filter_map(|parameter| {
                let syn::Type::Path(path) = &parameter.ty else {
                    return None;
                };
                path.path
                    .get_ident()
                    .filter(|name| projections.generated.contains(name))
                    .cloned()
            }));
    }
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: syn::Ident,
    pub ty: syn::Type,
}

impl syn::parse::Parse for Parameter {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let name = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty = input.parse()?;
        Ok(Self { name, ty })
    }
}

struct RawParser {
    parser: Parser,
    body: proc_macro2::TokenStream,
}

impl RawParser {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut recovery = None;
        let mut label = None;
        let mut lints = LintOverrides::default();
        for attr in input.call(Attribute::parse_outer)? {
            if attr.path().is_ident("recover") {
                if recovery.is_some() {
                    return Err(syn::Error::new_spanned(attr, "duplicate recover attribute"));
                }
                recovery = Some(Recovery::parse(attr)?);
            } else if attr.path().is_ident("label") {
                if label.is_some() {
                    return Err(syn::Error::new_spanned(attr, "duplicate label attribute"));
                }
                let description = attr.parse_args::<syn::LitStr>()?;
                if description.value().is_empty() {
                    return Err(syn::Error::new_spanned(
                        description,
                        "rule labels cannot be empty",
                    ));
                }
                label = Some(description);
            } else if let Some(attr) = lints.parse(attr)? {
                return Err(syn::Error::new_spanned(
                    attr,
                    "expected a recover, label, or grammar lint attribute",
                ));
            }
        }
        let vis = input.parse::<syn::Visibility>()?;
        let name = input.parse::<syn::Ident>()?;
        let mut template = input
            .peek(Token![<])
            .then(|| Template::parse(input))
            .transpose()?;
        let parameters = if input.peek(syn::token::Paren) {
            let parameters;
            syn::parenthesized!(parameters in input);
            let params =
                parameters.parse_terminated(|input| input.parse::<Parameter>(), Token![,])?;
            if params.is_empty() {
                return Err(parameters.error("expected at least one value parameter"));
            }
            params.into_iter().collect()
        } else {
            Vec::new()
        };
        if template.is_some() && !parameters.is_empty() {
            return Err(syn::Error::new(
                name.span(),
                "a grammar template cannot declare value parameters",
            ));
        }
        let mut ty = if input.parse::<Option<Token![->]>>()?.is_some() {
            input.parse::<syn::Type>()?
        } else {
            syn::parse_quote_spanned!(name.span()=> _)
        };
        if let Some(template) = &mut template {
            template.project_output(&mut ty);
        }

        let content;
        syn::braced!(content in input);

        Ok(Self {
            parser: Parser {
                vis,
                name,
                parameters,
                template,
                ty,
                rules: Vec::new(),
                recovery,
                label,
                lints,
                origin: None,
                display_name: None,
                scope: 0,
                entry_name: None,
                gates: Vec::new(),
            },
            body: content.parse()?,
        })
    }

    fn finish(mut self, signatures: &Signatures) -> syn::Result<Parser> {
        self.parser.rules = (|input: syn::parse::ParseStream| {
            let mut rules = Vec::new();
            while !input.is_empty() {
                rules.push(Rule::parse_in(input, signatures)?);
            }
            Ok(rules)
        })
        .parse2(self.body)
        .map_err(|error| self.parser.contextualize(error))?;
        Ok(self.parser)
    }
}

#[derive(Debug, Clone)]
pub enum Recovery {
    Synchronize {
        until: Vec<syn::LitStr>,
        before: Vec<syn::LitStr>,
        balanced: Vec<(syn::LitStr, syn::LitStr)>,
        fallback: Box<syn::Expr>,
    },
    Custom(syn::Path),
}

impl Recovery {
    fn parse(attr: Attribute) -> syn::Result<Self> {
        let mut until = None;
        let mut before = None;
        let mut fallback = None;
        let mut balanced = Vec::new();
        let mut custom = None;
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("using") {
                if custom.is_some() {
                    return Err(meta.error("duplicate custom recovery expression"));
                }
                custom = Some(meta.value()?.parse()?);
                return Ok(());
            }
            if meta.path.is_ident("balanced") {
                let content;
                syn::parenthesized!(content in meta.input);
                let open = synchronization_literal(content.parse()?)?;
                content.parse::<Token![,]>()?;
                let close = synchronization_literal(content.parse()?)?;
                if !content.is_empty() {
                    return Err(content.error("balanced requires an opening and closing token"));
                }
                if balanced
                    .iter()
                    .any(|(old, _): &(syn::LitStr, syn::LitStr)| old.value() == open.value())
                {
                    return Err(meta.error("an opening token can have only one closing token"));
                }
                balanced.push((open, close));
                return Ok(());
            }
            let target = if meta.path.is_ident("until") {
                &mut until
            } else if meta.path.is_ident("before") {
                &mut before
            } else if meta.path.is_ident("with") {
                if fallback.is_some() {
                    return Err(meta.error("duplicate fallback expression"));
                }
                fallback = Some(meta.value()?.parse()?);
                return Ok(());
            } else {
                return Err(meta.error(
                    "expected until(...), before(...), balanced(...), with = expression, or using = path",
                ));
            };
            if target.is_some() {
                return Err(meta.error("duplicate synchronization list"));
            }
            let content;
            syn::parenthesized!(content in meta.input);
            let literals =
                content.parse_terminated(|input| input.parse::<syn::Lit>(), Token![,])?;
            if literals.is_empty() {
                return Err(content.error("expected at least one synchronization token"));
            }
            *target = Some(
                literals
                    .into_iter()
                    .map(synchronization_literal)
                    .collect::<syn::Result<_>>()?,
            );
            Ok(())
        })?;
        if let Some(custom) = custom {
            if until.is_some() || before.is_some() || !balanced.is_empty() || fallback.is_some() {
                return Err(syn::Error::new_spanned(
                    &attr,
                    "using = path defines the entire recovery",
                ));
            }
            return Ok(Self::Custom(custom));
        }
        if until.is_none() && before.is_none() {
            return Err(syn::Error::new_spanned(
                &attr,
                "expected until(...) or before(...)",
            ));
        }
        Ok(Self::Synchronize {
            until: until.unwrap_or_default(),
            before: before.unwrap_or_default(),
            balanced,
            fallback: Box::new(
                fallback
                    .ok_or_else(|| syn::Error::new_spanned(&attr, "missing with = expression"))?,
            ),
        })
    }
}

fn synchronization_literal(literal: syn::Lit) -> syn::Result<syn::LitStr> {
    match literal {
        syn::Lit::Char(ch) => Ok(syn::LitStr::new(&ch.value().to_string(), ch.span())),
        syn::Lit::Str(text) if !text.value().is_empty() => Ok(text),
        other => Err(syn::Error::new_spanned(
            other,
            "expected a character or nonempty string literal",
        )),
    }
}

/// ```text
/// Rule ::= Production '=>' Expr
/// ```
#[derive(Debug, Clone)]
pub struct Rule {
    pub production: Production,
    pub predicate: Option<syn::Expr>,
    pub action: syn::Expr,
    pub fallible: bool,
}

impl Rule {
    fn parse_in(input: syn::parse::ParseStream, signatures: &Signatures) -> syn::Result<Self> {
        let production = Production::parse_in(input, signatures)?;
        let predicate = if input.peek(Token![if]) {
            input.parse::<Token![if]>()?;
            Some(input.parse::<syn::Expr>()?)
        } else {
            None
        };
        input.parse::<Token![=>]>()?;
        let fallible = input.parse::<Option<Token![?]>>()?.is_some();
        let action = input.parse::<syn::Expr>()?;
        if (requires_comma_to_be_match_arm(&action) && !input.is_empty()) || input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        Ok(Rule {
            production,
            predicate,
            action,
            fallible,
        })
    }
}

/// ```text
/// Production ::= Part+
/// ```
#[derive(Debug, Clone)]
pub struct Production {
    /// non-empty: (first, rest)
    pub parts: (Part, Vec<Part>),
}

impl Production {
    pub fn parts(&self) -> impl Iterator<Item = &Part> {
        std::iter::once(&self.parts.0).chain(self.parts.1.iter())
    }
}

impl Production {
    fn parse_in(input: syn::parse::ParseStream, signatures: &Signatures) -> syn::Result<Self> {
        let first_part = Part::parse_in(input, signatures)?;
        let mut rest_parts = Vec::new();
        while !input.is_empty()
            && !input.peek(Token![=>])
            && !input.peek(Token![|])
            && !input.peek(Token![if])
            && !input.peek(Token![>])
            && !input.peek(Token![,])
        {
            // Production ::= Part+
            rest_parts.push(Part::parse_in(input, signatures)?);
        }

        let parts = (first_part, rest_parts);
        Ok(Production { parts })
    }
}

#[derive(Debug, Clone)]
pub enum Capture {
    Named(Box<syn::Pat>, bool),
    Loud,
    Silent,
    NotSpecified,
}

/// ```text
/// Part ::= (Pat ':')? '@'? ('&' | '!')? Atom ('*' | '+' | '?')?
/// ```
#[derive(Debug, Clone)]
pub struct Part {
    pub capture: Capture,
    pub part: Atom,
}

impl Part {
    fn parse_in(input: syn::parse::ParseStream, signatures: &Signatures) -> syn::Result<Self> {
        let fork = input.fork();
        let capture = if let Ok(pat) = fork
            .call(syn::Pat::parse_single)
            .and_then(|pat| fork.parse::<Token![:]>().map(|_| pat))
        {
            // Choice ::= Pat ':' Atom ...
            input.advance_to(&fork);
            Some(pat)
        } else {
            None
        };

        let loud = input.parse::<Option<Token![@]>>()?.is_some();
        let silent = input.parse::<Option<Token![~]>>()?.is_some();
        if silent && (loud || capture.is_some()) {
            return Err(input.error("discarded grammar values cannot also be captured"));
        }

        let lookahead = if input.peek(Token![&]) {
            // Choice ::= ... '&' Atom ...
            input.parse::<Token![&]>()?;
            Some(true)
        } else if input.peek(Token![!]) {
            // Choice ::= ... '!' Atom ...
            input.parse::<Token![!]>()?;
            Some(false)
        } else {
            None
        };

        let atom = Atom::parse_in(input, signatures)?;
        let part = if input.peek(Token![*]) {
            // Choice ::= ... Atom '*'
            input.parse::<Token![*]>()?;
            Atom::Repeat(Box::new(atom))
        } else if input.peek(Token![+]) {
            // Choice ::= ... Atom '+'
            input.parse::<Token![+]>()?;
            Atom::Repeat1(Box::new(atom))
        } else if input.peek(Token![?]) {
            // Choice ::= ... Atom '?'
            input.parse::<Token![?]>()?;
            Atom::Optional(Box::new(atom))
        } else if input.peek(syn::token::Brace) {
            let bounds;
            syn::braced!(bounds in input);
            let min = Box::new(bounds.parse::<syn::Expr>()?);
            let max = if bounds.parse::<Option<Token![,]>>()?.is_some() {
                Some(Box::new(bounds.parse::<syn::Expr>()?))
            } else {
                None
            };
            if !bounds.is_empty() {
                return Err(bounds.error("expected one or two repetition bounds"));
            }
            Atom::Bounded(Box::new(atom), min, max)
        } else {
            atom
        };

        let part = if let Some(lookahead) = lookahead {
            if lookahead {
                Atom::LookAhead(Box::new(part))
            } else {
                Atom::LookAheadNot(Box::new(part))
            }
        } else {
            part
        };

        let capture = if let Some(capture) = capture {
            Capture::Named(Box::new(capture), loud)
        } else if loud {
            Capture::Loud
        } else if silent {
            Capture::Silent
        } else {
            Capture::NotSpecified
        };

        Ok(Part { capture, part })
    }
}

/// ```text
/// Atom ::= '(' Production ')'
///        | '[' Production ('|' Production)* ']'
///        | Terminal
///        | NonTerminal
/// Terminal ::= Literal | Pat | '<' Type '>'
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Library {
    Separated { required: bool, trailing: bool },
    Delimited,
    Terminated,
    ManyUntil,
}

impl Library {
    fn from_name(name: &syn::Ident) -> Option<Self> {
        match name.to_string().as_str() {
            "Separated" => Some(Self::Separated {
                required: false,
                trailing: false,
            }),
            "Separated1" => Some(Self::Separated {
                required: true,
                trailing: false,
            }),
            "SeparatedTrailing" => Some(Self::Separated {
                required: false,
                trailing: true,
            }),
            "Delimited" => Some(Self::Delimited),
            "Terminated" => Some(Self::Terminated),
            "ManyUntil" => Some(Self::ManyUntil),
            _ => None,
        }
    }

    fn arity(self) -> usize {
        if self == Self::Delimited {
            3
        } else {
            2
        }
    }

    fn expand(self, args: Vec<Production>, span: proc_macro2::Span) -> Atom {
        if let Self::Separated { required, trailing } = self {
            return Atom::List {
                args: Box::new(args.try_into().expect("list arity was checked")),
                required,
                trailing,
                span,
            };
        }

        fn group(body: Production) -> Atom {
            Atom::Sub(Box::new(body))
        }
        fn part(part: Atom) -> Part {
            Part {
                part,
                capture: Capture::NotSpecified,
            }
        }
        fn silent(body: Production) -> Part {
            Part {
                part: group(body),
                capture: Capture::Silent,
            }
        }
        fn sequence(first: Part, rest: Vec<Part>) -> Atom {
            group(Production {
                parts: (first, rest),
            })
        }

        let mut args = args.into_iter();
        let first = args.next().expect("library arity was checked");
        let second = args.next().expect("library arity was checked");
        match self {
            Self::Delimited => sequence(
                silent(first),
                vec![part(group(second)), silent(args.next().expect("delimiter"))],
            ),
            Self::Terminated => sequence(part(group(first)), vec![silent(second)]),
            Self::ManyUntil => {
                let probe = Atom::LookAheadNot(Box::new(group(second.clone())));
                let item = sequence(part(probe), vec![part(group(first))]);
                let repeat = Atom::Repeat(Box::new(item));
                sequence(part(repeat), vec![silent(second)])
            }
            Self::Separated { .. } => unreachable!(),
        }
    }
}

/// A template parameter substitutes one expression with its own local bindings.
#[derive(Debug, Clone)]
pub struct GrammarArgument {
    pub(crate) body: Rc<Production>,
    pub(crate) identity: usize,
    pub(crate) shape_scope: usize,
    pub(crate) uses_rust_scope: bool,
    pub(crate) scope: Option<usize>,
    pub(crate) slots: Option<Rc<[syn::Type]>>,
    pub(crate) constraint: Option<Box<syn::Type>>,
}

#[derive(Debug, Clone)]
pub enum Atom {
    Empty(proc_macro2::Span),
    End(proc_macro2::Span),
    Cut(proc_macro2::Span),
    Expect(syn::Lit, RepairStrategy),
    List {
        args: Box<[Production; 2]>,
        required: bool,
        trailing: bool,
        span: proc_macro2::Span,
    },
    SpanCapture(Box<Production>, bool, proc_macro2::Span),
    Bounded(Box<Atom>, Box<syn::Expr>, Option<Box<syn::Expr>>),
    Terminal(syn::Lit),
    PatTerminal(syn::Pat),
    TypePterminal(syn::Type),
    NonTerminal(syn::Ident),
    ValueCall(syn::Ident, Vec<syn::Expr>),
    TemplateCall(syn::Ident, Vec<syn::Type>, Vec<Production>),
    Argument(Rc<GrammarArgument>),
    Sub(Box<Production>),
    Choice(Box<Production>, Vec<Production>),
    Repeat(Box<Atom>),
    Repeat1(Box<Atom>),
    Optional(Box<Atom>),
    LookAhead(Box<Atom>),
    LookAheadNot(Box<Atom>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairStrategy {
    Insert,
    Delete,
    Replace,
}

impl syn::parse::Parse for RepairStrategy {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let name = input.parse::<syn::Ident>()?;
        match name.to_string().as_str() {
            "insert" => Ok(Self::Insert),
            "delete" => Ok(Self::Delete),
            "replace" => Ok(Self::Replace),
            _ => Err(syn::Error::new(
                name.span(),
                "expected insert, delete, or replace",
            )),
        }
    }
}

impl Atom {
    fn parse_in(input: syn::parse::ParseStream, signatures: &Signatures) -> syn::Result<Self> {
        let lookahead = input.lookahead1();
        let atom = if lookahead.peek(Token![^]) {
            Atom::Cut(input.parse::<Token![^]>()?.span)
        } else if lookahead.peek(syn::token::Paren) {
            // Atom ::= '(' Production ')'
            let content;
            syn::parenthesized!(content in input);
            Atom::Sub(Box::new(Production::parse_in(&content, signatures)?))
        } else if lookahead.peek(syn::token::Bracket) {
            // Atom ::= '[' Production ('|' Production)* ']'
            let content;
            syn::bracketed!(content in input);
            let first = Box::new(Production::parse_in(&content, signatures)?);
            let mut rest = Vec::new();
            while !content.is_empty() {
                content.parse::<Token![|]>()?;
                if !content.is_empty() {
                    rest.push(Production::parse_in(&content, signatures)?);
                }
            }
            Atom::Choice(first, rest)
        } else if lookahead.peek(syn::Lit) {
            // Atom ::= Terminal
            Atom::Terminal(input.parse()?)
        } else if lookahead.peek(Token![<]) {
            // Atom ::= '<' Type '>'
            input.parse::<Token![<]>()?;
            let ty = input.parse::<syn::Type>()?;
            input.parse::<Token![>]>()?;
            Atom::TypePterminal(ty)
        } else if lookahead.peek(syn::Ident) {
            let peek = input.fork();
            let ident = peek.parse::<syn::Ident>()?;
            if let Some(CallSyntax::Template(count)) = signatures.get(&ident) {
                input.advance_to(&peek);
                input.parse::<Token![<]>()?;
                let types = parse_explicit_types(input);
                let mut args = Vec::new();
                while !input.peek(Token![>]) {
                    args.push(Production::parse_in(input, signatures)?);
                    if !input.peek(Token![>]) {
                        input.parse::<Token![,]>()?;
                    }
                }
                input.parse::<Token![>]>()?;
                if args.len() != *count {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!("{ident} expects {count} grammar arguments"),
                    ));
                }
                return Ok(Atom::TemplateCall(ident, types, args));
            }
            if let Some(library) = Library::from_name(&ident).filter(|_| peek.peek(Token![<])) {
                input.advance_to(&peek);
                input.parse::<Token![<]>()?;
                let mut args = Vec::new();
                while !input.peek(Token![>]) {
                    args.push(Production::parse_in(input, signatures)?);
                    if !input.peek(Token![>]) {
                        input.parse::<Token![,]>()?;
                    }
                }
                input.parse::<Token![>]>()?;
                if args.len() != library.arity() {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!("{ident} expects {} grammar arguments", library.arity()),
                    ));
                }
                return Ok(library.expand(args, ident.span()));
            }
            if ident == "Expect" && peek.peek(Token![<]) {
                input.advance_to(&peek);
                input.parse::<Token![<]>()?;
                let literal = input.parse()?;
                let strategy = if input.parse::<Option<Token![,]>>()?.is_some() {
                    input.parse()?
                } else {
                    RepairStrategy::Insert
                };
                input.parse::<Token![>]>()?;
                return Ok(Atom::Expect(literal, strategy));
            }
            if (ident == "Spanned" || ident == "Lexeme") && peek.peek(Token![<]) {
                input.advance_to(&peek);
                input.parse::<Token![<]>()?;
                let body = Production::parse_in(input, signatures)?;
                input.parse::<Token![>]>()?;
                return Ok(Atom::SpanCapture(
                    Box::new(body),
                    ident == "Lexeme",
                    ident.span(),
                ));
            }
            if ident == "empty" || ident == "end" {
                input.parse::<syn::Ident>()?;
                return Ok(if ident == "empty" {
                    Atom::Empty(ident.span())
                } else {
                    Atom::End(ident.span())
                });
            }
            if peek.peek(Token![::]) {
                Atom::PatTerminal(input.call(syn::Pat::parse_single)?)
            } else if let Some(CallSyntax::Value(count)) = signatures.get(&ident) {
                input.advance_to(&peek);
                let arguments;
                syn::parenthesized!(arguments in input);
                let arguments: Vec<_> = arguments
                    .parse_terminated(|input| input.parse::<syn::Expr>(), Token![,])?
                    .into_iter()
                    .collect();
                if arguments.len() != *count {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!("{ident} expects {count} value arguments"),
                    ));
                }
                Atom::ValueCall(ident, arguments)
            } else {
                Atom::NonTerminal(input.parse()?)
            }
        } else {
            Err(lookahead.error())?
        };

        Ok(atom)
    }
}

fn parse_explicit_types(input: syn::parse::ParseStream) -> Vec<syn::Type> {
    let trial = input.fork();
    let mut types = Vec::new();
    loop {
        let Ok(ty) = trial.parse::<syn::Type>() else {
            return Vec::new();
        };
        types.push(ty);
        if trial.parse::<Option<Token![;]>>().ok().flatten().is_some() {
            input.advance_to(&trial);
            return types;
        }
        if trial.parse::<Token![,]>().is_err() {
            return Vec::new();
        }
    }
}

#[derive(Debug)]
pub struct LexerMod {
    pub attrs: Vec<syn::Attribute>,
    pub mod_name: syn::Ident,
    pub items: Vec<syn::Item>,
    pub lexers: Vec<Lexer>,
    pub config: ModuleConfig,
}

impl LexerMod {
    pub fn parse(
        attrs: Vec<Attribute>,
        mod_name: syn::Ident,
        content: syn::parse::ParseStream,
    ) -> syn::Result<Self> {
        let (config, common_attrs) = ModuleConfig::parse(attrs)?;

        let mut lexers = vec![];
        let mut items = vec![];
        while !content.is_empty() {
            let fork = content.fork();
            if fork.parse::<syn::Visibility>().is_ok()
                && fork.parse::<syn::Ident>().is_ok()
                && (fork.peek(Token![->])
                    || fork.peek(syn::token::Paren)
                    || fork.peek(syn::token::Brace))
            {
                lexers.push(content.parse::<Lexer>()?);
            } else {
                items.push(content.parse::<syn::Item>()?);
            }
        }

        Ok(Self {
            attrs: common_attrs,
            mod_name,
            items,
            lexers,
            config,
        })
    }
}

/// ```text
/// Lexer ::= Vis Name ('(' Parameter* ')')? ('->' Type)? '{' LexerRule+ '}'
/// ```
#[derive(Debug)]
pub struct Lexer {
    pub vis: syn::Visibility,
    pub name: syn::Ident,
    pub ty: Option<syn::Type>,
    pub inputs: Punctuated<syn::PatType, Token![,]>,
    pub rules: Vec<LexerRule>,
}

impl syn::parse::Parse for Lexer {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let vis = input.parse()?;
        let name = input.parse()?;
        let ty = if input.peek(Token![->]) {
            input.parse::<Token![->]>()?;
            Some(input.parse()?)
        } else {
            None
        };

        let inputs = if input.peek(syn::token::Paren) {
            // Lexer ::= Vis Name '(' Parameter* ')'
            let content;
            syn::parenthesized!(content in input);
            Punctuated::<syn::PatType, Token![,]>::parse_terminated(&content)?
        } else {
            Punctuated::new()
        };

        let content;
        syn::braced!(content in input);

        let mut rules = vec![];
        while !content.is_empty() {
            let rule = content.parse::<LexerRule>()?;
            rules.push(rule);
        }

        Ok(Self {
            vis,
            name,
            ty,
            inputs,
            rules,
        })
    }
}

/// ```text
/// LexerRule ::= LexerPattern '=>' Expr
/// ```
#[derive(Debug)]
pub struct LexerRule {
    pub pattern: LexerPattern,
    pub action: syn::Expr,
    pub fallible: bool,
}

impl syn::parse::Parse for LexerRule {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let pattern = input.parse::<LexerPattern>()?;
        input.parse::<Token![=>]>()?;
        let fallible = input.parse::<Option<Token![?]>>()?.is_some();
        let action = input.parse::<syn::Expr>()?;
        if (requires_comma_to_be_match_arm(&action) && !input.is_empty()) || input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        Ok(LexerRule {
            pattern,
            action,
            fallible,
        })
    }
}

/// ```text
/// LexerPattern ::= Regex | Name
/// ```
#[derive(Debug)]
pub enum LexerPattern {
    Regex(syn::LitStr),
    Name(syn::Ident),
}

impl syn::parse::Parse for LexerPattern {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let lookahead = input.lookahead1();
        if lookahead.peek(syn::Ident) {
            let ident = input.parse()?;
            Ok(Self::Name(ident))
        } else if lookahead.peek(syn::LitStr) {
            let regex = input.parse()?;
            Ok(Self::Regex(regex))
        } else {
            Err(lookahead.error())
        }
    }
}

fn requires_comma_to_be_match_arm(expr: &syn::Expr) -> bool {
    use syn::Expr;
    !matches!(
        expr,
        Expr::If(_)
            | Expr::Match(_)
            | Expr::Block(_)
            | Expr::Unsafe(_)
            | Expr::While(_)
            | Expr::Loop(_)
            | Expr::ForLoop(_)
            | Expr::TryBlock(_)
            | Expr::Const(_)
    )
}

#[cfg(test)]
mod tests {
    use super::{Mod, ParseIt};

    #[test]
    fn duplicate_lexer_patterns_have_a_named_lint() {
        let input: ParseIt = syn::parse_quote! {
            #[lexer]
            #[deny(unreachable_lexer_rule)]
            mod words { Word -> () { "a" => (), "a" => (), } }
        };
        let Mod::Lexer(lexer) = input.mods.into_iter().next().unwrap() else {
            panic!("expected lexer module");
        };
        let error = lexer.compile().unwrap_err().to_string();
        assert!(error.contains("earlier rule of lexer"));
        assert!(error.contains("unreachable_lexer_rule"));
    }

    #[test]
    fn lexer_options_use_the_same_validation_as_parser_options() {
        let input = syn::parse2::<ParseIt>(quote::quote! {
            #[lexer]
            #[parse_it(crate = "crate::runtime", debug = true)]
            mod words { Word -> () { "a" => (), } }
        })
        .unwrap();
        let Mod::Lexer(lexer) = &input.mods[0] else {
            panic!("expected lexer module");
        };
        assert!(lexer.config.debug);
        assert!(lexer.config.crate_name.is_some());

        let error = syn::parse2::<ParseIt>(quote::quote! {
            #[lexer]
            #[parse_it(typo = "value")]
            mod words { Word -> () { "a" => (), } }
        })
        .unwrap_err();
        assert!(error.to_string().contains("unknown parse_it option"));
    }
}
