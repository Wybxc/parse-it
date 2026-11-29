mod scopes;

use std::cell::{Cell, RefCell};

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{visit_mut::VisitMut, Ident};

use crate::syntax::{Recovery, RepairStrategy};

use super::{
    capture::{generated, materialize, SequenceScope},
    core::{
        sequence_demands, Bounds, Construction, EnvironmentSpec, ExternalId, Grammar, Kind, Node,
        Rule, RuleId, Terminal,
    },
    summary::disjoint_literal_heads,
};

struct Context {
    crate_name: TokenStream,
    debug: bool,
    optimize: bool,
    lexer: Ident,
    memo_type: Ident,
    memos: Ident,
    externals: Vec<crate::syntax::External>,
    environment: EnvironmentSpec,
    recursion_groups: Vec<Vec<RuleId>>,
    deferred: Vec<bool>,
    scope_depths: Vec<usize>,
    scope_gates: Vec<Vec<syn::Attribute>>,
    fragment_count: Cell<usize>,
    fragments: RefCell<Vec<Fragment>>,
}

struct Fragment {
    scope: usize,
    name: Ident,
    gates: Vec<syn::Attribute>,
    declaration: TokenStream,
}

impl Context {
    fn gates<'a>(&'a self, rule: &'a Rule) -> Vec<&'a syn::Attribute> {
        self.scope_gates[rule.scope]
            .iter()
            .chain(&rule.gates)
            .collect()
    }

    fn external_path(&self, id: ExternalId, scope: usize) -> TokenStream {
        let external = &self.externals[id.0];
        let function = &external.function;
        let first = &function.segments[0];
        if scope == external.scope || function.leading_colon.is_some() || first.ident == "crate" {
            return quote!(#function);
        }
        let depth = self.scope_depths[scope] - self.scope_depths[external.scope];
        let up = (0..depth).map(|_| quote!(super::));
        if first.ident == "super" {
            return quote!(#(#up)* #function);
        }
        let tail = function.segments.iter().skip(1);
        if first.ident == "self" {
            quote!(#(#up)* #(#tail)::* )
        } else {
            let prefix = external_prefix(id);
            let arguments = &first.arguments;
            quote!(#(#up)* #prefix #arguments #( :: #tail )*)
        }
    }

    fn environment_declaration(&self) -> TokenStream {
        if !self.environment.active() {
            return TokenStream::new();
        }
        let runtime = &self.crate_name;
        let name = generated("__ParseItEnvironment");
        let context = if self.environment.context {
            quote!(Context)
        } else {
            quote!(())
        };
        let state = if self.environment.state {
            quote!(State)
        } else {
            quote!(())
        };
        let recognition = if self.environment.recognition {
            quote!(RecognitionState)
        } else {
            quote!(())
        };
        let track = self.environment.transactional();
        quote!(type #name<'env> = #runtime::effects::Managed<'env, #context, #state, #recognition, #track>;)
    }

    fn parser_state(&self) -> (TokenStream, TokenStream) {
        let runtime = &self.crate_name;
        let lexer = &self.lexer;
        if self.environment.active() {
            let name = generated("__ParseItEnvironment");
            (
                quote!('src, 'env),
                quote!(#runtime::ParserState<'src, #lexer, #name<'env>>),
            )
        } else {
            (quote!('src), quote!(#runtime::ParserState<'src, #lexer>))
        }
    }

    fn with_effects(&self, state: &Ident, expression: TokenStream) -> TokenStream {
        if !self.environment.active() {
            return expression;
        }
        let context = effect_binding(self.environment.context, "context");
        let construction = effect_binding(self.environment.state, "state");
        let recognition = effect_binding(self.environment.recognition, "recognition");
        quote! { #state.environment().with(|#context, #construction, #recognition| #expression) }
    }
}

fn effect_binding(enabled: bool, name: &str) -> TokenStream {
    if enabled {
        let name = Ident::new(name, Span::call_site());
        quote!(#name)
    } else {
        quote!(_)
    }
}

impl Grammar {
    pub fn expand(self) -> Result<TokenStream, TokenStream> {
        let runtime_source = self.crate_name;
        let alias = runtime_alias();
        let context = Context {
            crate_name: quote!(#alias),
            lexer: generated("__ParseItLexer"),
            debug: self.debug,
            optimize: self.optimize && !self.environment.transactional(),
            memo_type: generated("__ParseItMemos"),
            memos: generated("__parse_it_memos"),
            externals: self.externals,
            environment: self.environment,
            recursion_groups: self.recursion_groups,
            deferred: self.rules.iter().map(|rule| rule.deferred).collect(),
            scope_depths: self
                .modules
                .iter()
                .map(|module| module.path.len())
                .collect(),
            scope_gates: self
                .modules
                .iter()
                .map(|scope| {
                    crate::syntax::RustModule::gates(&self.modules, &scope.path)
                        .into_iter()
                        .cloned()
                        .collect()
                })
                .collect(),
            fragment_count: Cell::new(0),
            fragments: RefCell::default(),
        };
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let fields = self.rules.iter().map(|rule| {
            let emit = memo_field(rule.id, false);
            let check = memo_field(rule.id, true);
            let gates = context.gates(rule);
            if rule.recursion_group.is_some() {
                let alias = output_alias(&rule.name);
                let output = quote!(#alias<'src>);
                let output = if rule.deferred {
                    quote!(#runtime::memo::Derivation<'src, #output>)
                } else {
                    output
                };
                quote! { #(#gates)* #emit: #runtime::memo::GroupMemo<#output>, #(#gates)* #check: #runtime::memo::GroupMemo<()>, }
            } else {
                let emit = rule.memo.emit_failures.then(|| quote!(#(#gates)* #emit: #runtime::memo::FailureMemo,));
                let check = rule.memo.check_results.then(|| quote!(#(#gates)* #check: #runtime::memo::CheckMemo,));
                quote!(#emit #check)
            }
        });
        let groups = (0..context.recursion_groups.len()).map(|group| {
            let emit = group_field(group, false);
            let check = group_field(group, true);
            quote! { #emit: #runtime::memo::RecursionGroup, #check: #runtime::memo::RecursionGroup }
        });
        let environment = context.environment_declaration();
        let attrs = self.attrs;
        let module = self.mod_name;
        let warnings = self.lint_warnings;
        let arena = context
            .deferred
            .iter()
            .any(|enabled| *enabled)
            .then(|| quote!(__derivation_arena: #runtime::memo::DerivationArena<'src>,));
        let prelude = quote! {
            #warnings
            #environment
            #[derive(Default)]
            pub(crate) struct #memo_type<'src> {
                source: ::std::marker::PhantomData<&'src str>,
                #(#fields)*
                #(#groups,)*
                #arena
            }
        };
        Ok(scopes::emit(
            scopes::Surface {
                attrs,
                name: module,
                modules: self.modules,
                runtime_source,
            },
            &self.rules,
            &context,
            prelude,
        ))
    }
}

pub(super) fn runtime_alias() -> Ident {
    generated("__parse_it_runtime")
}

pub(super) fn output_alias(name: &Ident) -> Ident {
    let name = name.to_string();
    format_ident!(
        "__parse_it_output_{}",
        name.trim_start_matches("r#"),
        span = Span::mixed_site()
    )
}

fn entry_ident(id: RuleId) -> Ident {
    format_ident!("__ParseItEntry{}", id.0, span = Span::mixed_site())
}

fn memo_field(id: RuleId, checking: bool) -> Ident {
    let id = id.0;
    let prefix = if checking { "check" } else { "emit" };
    format_ident!("__memo_{}_{}", prefix, id, span = Span::mixed_site())
}

fn rule_function(id: RuleId, checking: bool) -> Ident {
    let id = id.0;
    let mode = if checking { "check" } else { "parse" };
    format_ident!("__parse_it_{}_rule_{}", mode, id, span = Span::mixed_site())
}

fn group_field(group: usize, checking: bool) -> Ident {
    let mode = if checking { "check" } else { "parse" };
    format_ident!(
        "__parse_it_{}_group_{}",
        mode,
        group,
        span = Span::mixed_site()
    )
}

fn external_prefix(id: ExternalId) -> Ident {
    format_ident!("__parse_it_external_{}", id.0, span = Span::mixed_site())
}

fn candidate_function(id: RuleId, checking: bool) -> Ident {
    let id = id.0;
    let mode = if checking { "check" } else { "parse" };
    format_ident!(
        "__parse_it_{}_candidate_{}",
        mode,
        id,
        span = Span::mixed_site()
    )
}

impl Rule {
    fn emit(&self, context: &Context) -> TokenStream {
        let name = entry_ident(self.id);
        let emit = self.method(context, false);
        let check = self.method(context, true);
        if matches!(self.vis, syn::Visibility::Inherited) {
            return quote!(#emit #check);
        }

        let (argument_types, argument_lifetimes) = self.entry_arguments();
        let entry = self.entry_impl(context, &argument_types, &argument_lifetimes);
        let convenience = if !context.environment.active() && self.parameters.is_empty() {
            self.parse_it_impl(context)
        } else {
            let methods = self.entry_methods(context, &argument_types, &argument_lifetimes);
            quote!(impl #name { #methods })
        };
        let authored_name = self
            .entry_name
            .as_ref()
            .expect("public rules have an entry name")
            .to_string();
        let debug_name = authored_name.strip_prefix("r#").unwrap_or(&authored_name);
        let visibility = scopes::entry_visibility(&self.vis, context.scope_depths[self.scope]);
        quote! {
            #emit
            #check
            #[derive(Default, Clone, Copy)]
            #visibility struct #name { _entry: () }
            impl ::std::fmt::Debug for #name {
                fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                    formatter.debug_struct(#debug_name).field("_entry", &self._entry).finish()
                }
            }
            #entry
            #convenience
        }
    }

    fn entry_arguments(&self) -> (Vec<syn::Type>, Vec<syn::Lifetime>) {
        let mut types = self
            .parameters
            .iter()
            .map(|param| param.ty.clone())
            .collect::<Vec<_>>();
        let mut visitor = EntryLifetimes::default();
        for ty in &mut types {
            visitor.visit_type_mut(ty);
        }
        (types, visitor.names)
    }

    fn entry_impl(
        &self,
        context: &Context,
        argument_types: &[syn::Type],
        argument_lifetimes: &[syn::Lifetime],
    ) -> TokenStream {
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let name = entry_ident(self.id);
        let lexer = &context.lexer;
        let output = &self.output;
        let parse_rule = rule_function(self.id, false);
        let check_rule = rule_function(self.id, true);
        let (lifetimes, state_type) = context.parser_state();
        let environment = if context.environment.active() {
            let name = generated("__ParseItEnvironment");
            quote!(#name<'env>)
        } else {
            quote!(())
        };
        let input = generated("__parse_it_input");
        let memos = &context.memos;
        let names = self
            .parameters
            .iter()
            .map(|param| &param.name)
            .collect::<Vec<_>>();
        let arguments = quote!((#(#argument_types,)*));
        let materialize = self.deferred.then(|| quote!(.map(|value| value.build())));
        let pattern = quote!((#(#names,)*));
        quote! {
            impl<#lifetimes #(, #argument_lifetimes)*>
                #runtime::ParseEntry<'src, #lexer, #environment, #arguments> for #name
            {
                type Output = #output;

                fn parse_rule(&self, #input: &mut #state_type, #pattern: #arguments)
                    -> Result<Self::Output, #runtime::Failure>
                {
                    let #memos = #memo_type::default();
                    #parse_rule(#input, &#memos #(, #names)*) #materialize
                }

                fn recognize_rule(&self, #input: &mut #state_type, #pattern: #arguments)
                    -> Result<(), #runtime::Failure>
                {
                    let #memos = #memo_type::default();
                    #check_rule(#input, &#memos #(, #names)*)
                }
            }
        }
    }

    fn parse_it_impl(&self, context: &Context) -> TokenStream {
        let runtime = &context.crate_name;
        let name = entry_ident(self.id);
        let lexer = &context.lexer;
        let output = &self.output;
        quote! {
            impl #runtime::ParseIt for #name {
                type Lexer = #lexer;
                type Output<'src> = #output;

                fn parse_stream<'src>(&self, input: &mut #runtime::ParserState<'src, #lexer>)
                    -> Result<Self::Output<'src>, #runtime::Error>
                {
                    #runtime::ParseEntry::parse_input(self, input, ())
                }

                fn parse<'src>(&self, source: &'src str) -> Result<Self::Output<'src>, #runtime::Error> {
                    #runtime::ParseEntry::parse_complete_input(self, &mut #runtime::ParserState::new(source), ())
                }

                fn parse_prefix<'src>(&self, source: &'src str) -> Result<#runtime::Prefix<Self::Output<'src>>, #runtime::Error> {
                    #runtime::ParseEntry::parse_prefix_input(self, &mut #runtime::ParserState::new(source), ())
                }

                fn check(&self, source: &str) -> Result<(), #runtime::Error> {
                    #runtime::ParseEntry::check_input(self, &#runtime::ParserState::new(source), ())
                }

                fn parse_recovering<'src>(&self, source: &'src str) -> #runtime::ParseReport<Self::Output<'src>> {
                    #runtime::ParseEntry::recover_input(self, &mut #runtime::ParserState::new(source), || ())
                }

                fn parse_syntax<'src>(&self, source: &'src str) -> #runtime::SyntaxTree<'src> {
                    #runtime::ParseEntry::syntax_input(self, &#runtime::ParserState::new(source), || ())
                }

                fn syntax_in_session<'src>(&self, input: &#runtime::ParserState<'src, #lexer>) -> #runtime::SyntaxTree<'src> {
                    #runtime::ParseEntry::syntax_input(self, input, || ())
                }

                fn parse_syntax_once<'src>(&self, source: &'src str) -> #runtime::SyntaxTree<'src> {
                    #runtime::ParseEntry::syntax_once_input(self, &#runtime::ParserState::new(source), ())
                }
            }
        }
    }

    fn entry_methods(
        &self,
        context: &Context,
        argument_types: &[syn::Type],
        argument_lifetimes: &[syn::Lifetime],
    ) -> TokenStream {
        let runtime = &context.crate_name;
        let output = &self.output;
        let env = context.environment;
        let (lifetimes, state_type) = context.parser_state();
        let method = |name: &str| {
            if !env.active() {
                return format_ident!("{name}");
            }
            let suffix = match (env.context, env.state, env.recognition) {
                (true, false, false) => "_context",
                (false, true, false) => "_state",
                (false, false, true) => "_recognition",
                _ => "",
            };
            format_ident!("{name}_with{suffix}")
        };
        let parse = method("parse");
        let prefix = method("parse_prefix");
        let stream = method("parse_stream");
        let check = method("check");
        let recover = method("parse_recovering");
        let syntax = method("parse_syntax");
        let syntax_once = method("parse_syntax_once");
        let session = method("session");
        let input = generated("__parse_it_input");
        let source = generated("__parse_it_source");
        let mut env_params = Vec::new();
        let mut env_names = Vec::new();
        let session_method = env.active().then(|| {
            let env_type = generated("__ParseItEnvironment");
            let mut slots = Vec::new();
            for (enabled, key, ty, mutable) in [
                (env.context, "__parse_it_context", "Context", false),
                (env.state, "__parse_it_build_state", "State", true),
                (env.recognition, "__parse_it_recognition_state", "RecognitionState", true),
            ] {
                let name = generated(key);
                let ty = Ident::new(ty, Span::call_site());
                if enabled {
                    env_names.push(name.clone());
                    env_params.push(if mutable {
                        quote!(#name: &'env mut #ty)
                    } else {
                        quote!(#name: &'env #ty)
                    });
                }
                slots.push(match (enabled, mutable) {
                    (true, false) => quote!(#name),
                    (true, true) => quote!(#runtime::effects::EffectSlot::Borrowed(#name)),
                    (false, false) => quote!(&()),
                    (false, true) => quote!(#runtime::effects::EffectSlot::Owned(())),
                });
            }
            quote! {
                pub fn #session<#lifetimes>(&self, #source: &'src str #(, #env_params)*)
                    -> #state_type
                {
                    let environment = #env_type::with_slots(#(#slots),*);
                    #runtime::ParserState::with_environment(#source, Default::default(), environment)
                }
            }
        });

        let create_input = if env.active() {
            quote!(self.#session(#source #(, #env_names)*))
        } else {
            quote!(#runtime::ParserState::new(#source))
        };
        let args = self.parameter_declarations();
        let names = self
            .parameters
            .iter()
            .map(|parameter| &parameter.name)
            .collect::<Vec<_>>();
        let arguments = quote!((#(#names,)*));
        let replay = names
            .iter()
            .zip(argument_types)
            .map(|(name, ty)| quote!(mut #name: impl #runtime::ReplayArgument<#ty>))
            .collect::<Vec<_>>();
        let replay_arguments = quote!(|| (#(#runtime::ReplayArgument::replay(&mut #names),)*));

        quote! {
            #session_method

            pub fn #parse<#lifetimes>(&self, #source: &'src str #(, #env_params)* #(, #args)*)
                -> Result<#output, #runtime::Error>
            {
                #runtime::ParseEntry::parse_complete_input(self, &mut #create_input, #arguments)
            }

            pub fn #prefix<#lifetimes>(&self, #source: &'src str #(, #env_params)* #(, #args)*)
                -> Result<#runtime::Prefix<#output>, #runtime::Error>
            {
                #runtime::ParseEntry::parse_prefix_input(self, &mut #create_input, #arguments)
            }

            pub fn #stream<#lifetimes>(&self, #input: &mut #state_type #(, #args)*)
                -> Result<#output, #runtime::Error>
            {
                #runtime::ParseEntry::parse_input(self, #input, #arguments)
            }

            pub fn #check<#lifetimes>(&self, #source: &'src str #(, #env_params)* #(, #args)*)
                -> Result<(), #runtime::Error>
            {
                #runtime::ParseEntry::check_input(self, &#create_input, #arguments)
            }

            pub fn #recover<#lifetimes #(, #argument_lifetimes)*>(
                &self, #source: &'src str #(, #env_params)* #(, #replay)*
            ) -> #runtime::ParseReport<#output> {
                #runtime::ParseEntry::recover_input(self, &mut #create_input, #replay_arguments)
            }

            pub fn #syntax<#lifetimes #(, #argument_lifetimes)*>(
                &self, #source: &'src str #(, #env_params)* #(, #replay)*
            ) -> #runtime::SyntaxTree<'src> {
                #runtime::ParseEntry::syntax_input(self, &#create_input, #replay_arguments)
            }

            pub fn #syntax_once<#lifetimes>(&self, #source: &'src str #(, #env_params)* #(, #args)*)
                -> #runtime::SyntaxTree<'src>
            {
                #runtime::ParseEntry::syntax_once_input(self, &#create_input, #arguments)
            }
        }
    }

    fn parameter_declarations(&self) -> Vec<TokenStream> {
        self.parameters
            .iter()
            .map(|parameter| {
                let name = &parameter.name;
                let ty = &parameter.ty;
                quote!(#name: #ty)
            })
            .collect()
    }

    fn method(&self, context: &Context, checking: bool) -> TokenStream {
        let runtime = &context.crate_name;
        let gates = &self.gates;
        let full_gates = context.gates(self);
        let memo_type = &context.memo_type;
        let memos = &context.memos;
        let name = &self.display_name;
        let state = generated("__parse_it_state");
        let method = rule_function(self.id, checking);
        let parameters = self.parameter_declarations();
        let allow_unused_parameters = checking.then(|| quote!(#[allow(unused_variables)]));
        let (lifetimes, state_type) = context.parser_state();
        let output = if checking {
            quote!(())
        } else {
            let output = &self.output;
            if self.deferred {
                quote!(#runtime::memo::Derivation<'src, #output>)
            } else {
                quote!(#output)
            }
        };
        let mut emitter = Emitter {
            context,
            next_ident: 0,
            mode: if checking {
                EmitMode::Check
            } else if self.deferred {
                EmitMode::Plan
            } else {
                EmitMode::Value
            },
            rule_output: &self.output,
            scope: self.scope,
            gates: &full_gates,
        };
        let parser = if self.iterative_prefix != 0
            && checking
            && context.environment.recognition
            && self.body.constructs_recognition()
        {
            let parse_rule = rule_function(self.id, false);
            return quote! {
                #(#gates)*
                pub(crate) fn #method<#lifetimes>(#state: &mut #state_type, #memos: &#memo_type<'src>)
                    -> Result<(), #runtime::Failure>
                {
                    #parse_rule(#state, #memos).map(|_| ())
                }
            };
        } else if self.iterative_prefix != 0 {
            emitter.iterate(self, &state)
        } else {
            emitter.node(&self.body, &state, true)
        };
        let recovery = self.recovery.as_ref().filter(|_| !checking);
        let recovery_point = recovery.is_some();
        let recovery_state = generated("__recovery_state");
        let error = generated("__recovery_error");
        let recover = if let Some(recovery) = recovery {
            let label = self.label.as_ref().map(|label| quote! {
                let #error = #recovery_state.describe_rule(#recovery_state.cursor(), #label, #error);
            });
            let body = match recovery {
                Recovery::Synchronize {
                    until,
                    before,
                    balanced,
                    fallback,
                } => {
                    let balanced = balanced.iter().map(|(open, close)| quote!((#open, #close)));
                    let fallback = context.with_effects(&recovery_state, quote!((|| #fallback)()));
                    quote! {
                        #recovery_state.recover_until(#error, &[#(#until),*], &[#(#before),*], &[#(#balanced),*])?;
                        Ok(#fallback)
                    }
                }
                Recovery::Custom(function) => {
                    quote! { #recovery_state.recover_with(#error, #function) }
                }
            };
            quote! { |#recovery_state, #error| { #label #body } }
        } else {
            quote!(|_, error| Err(error))
        };
        let mut candidate_declaration = TokenStream::new();
        let parse = if let Some((group, member)) = self.recursion_group {
            let group_field = group_field(group, checking);
            let table = memo_field(self.id, checking);
            let members = &context.recursion_groups[group];
            let len = members.len();
            if len == 1 {
                quote! {
                    #memos.#group_field.parse_single(
                        #state, &#memos.#table, #recovery_point, |#state| #parser, #recover,
                    )
                }
            } else {
                let candidate = candidate_function(self.id, checking);
                candidate_declaration = quote! {
                    #(#gates)*
                    pub(crate) fn #candidate<#lifetimes>(#state: &mut #state_type, #memos: &#memo_type<'src>)
                        -> Result<#output, #runtime::Failure>
                    {
                        #parser
                    }
                };
                let growth = generated("__parse_it_growth");
                let additions = members.iter().enumerate().map(|(index, &id)| {
                let table = memo_field(id, checking);
                let candidate = candidate_function(id, checking);
                quote! {
                    if #growth.needs(#index) {
                        advanced |= #memos.#table.grow(#state, #growth, |fork| #candidate(fork, #memos));
                    }
                }
            });
                let tables = members.iter().map(|&id| memo_field(id, checking));
                let driver = quote! {
                    #memos.#group_field.parse(
                        #state, #member, #len, &#memos.#table,
                        |#state, #growth| {
                            let mut advanced = false;
                            #(#additions)*
                            advanced
                        },
                        |#growth| { #(#memos.#tables.clear(#growth);)* },
                    )
                };
                if recovery_point {
                    quote! {
                        if #memos.#group_field.is_active(#state) {
                            #driver
                        } else {
                            #state.rule(true, |#state| #driver, #recover)
                        }
                    }
                } else {
                    driver
                }
            }
        } else {
            quote! { #state.rule(#recovery_point, |#state| #parser, #recover) }
        };
        let memoize = if checking {
            self.memo.check_results
        } else {
            self.memo.emit_failures
        };
        let parse = if memoize {
            let table = memo_field(self.id, checking);
            quote!(#memos.#table.parse(#state, |#state| #parse))
        } else {
            parse
        };
        let parse = if let Some(label) = &self.label {
            let start = generated("__parse_it_rule_start");
            quote! {{
                let #start = #state.cursor();
                #parse.map_err(|failure| #state.describe_rule(#start, #label, failure))
            }}
        } else {
            parse
        };
        let parse = if checking && self.memo.replay_syntax {
            let id = self.id.0;
            quote!(#state.replay_syntax_rule(#id, #name, |#state| #parse))
        } else {
            quote!(#state.syntax_rule(#name, |#state| #parse))
        };
        let trace = if context.debug {
            quote! {
                ::std::eprintln!("{} at byte {}: {}", #name, #state.offset(),
                    if result.is_ok() { "matched" } else { "failed" });
            }
        } else {
            TokenStream::new()
        };
        quote! {
            #candidate_declaration
            #(#gates)*
            #allow_unused_parameters
            pub(crate) fn #method<#lifetimes>(
                #state: &mut #state_type,
                #memos: &#memo_type<'src>,
                #(#parameters,)*
            ) -> ::std::result::Result<#output, #runtime::Failure> {
                let result = #parse;
                #trace
                result
            }
        }
    }
}

#[derive(Default)]
struct EntryLifetimes {
    names: Vec<syn::Lifetime>,
}

impl EntryLifetimes {
    fn insert(&mut self) -> syn::Lifetime {
        let name = syn::Lifetime::new(
            &format!("'__parse_it_arg_{}", self.names.len()),
            Span::mixed_site(),
        );
        self.names.push(name.clone());
        name
    }
}

impl VisitMut for EntryLifetimes {
    fn visit_type_reference_mut(&mut self, ty: &mut syn::TypeReference) {
        if ty.lifetime.is_none() {
            ty.lifetime = Some(self.insert());
        }
        syn::visit_mut::visit_type_reference_mut(self, ty);
    }

    fn visit_lifetime_mut(&mut self, lifetime: &mut syn::Lifetime) {
        if lifetime.ident == "_" {
            *lifetime = self.insert();
        }
    }

    // A function type owns the elided lifetimes in its own signature.
    fn visit_type_bare_fn_mut(&mut self, _: &mut syn::TypeBareFn) {}
    fn visit_parenthesized_generic_arguments_mut(
        &mut self,
        _: &mut syn::ParenthesizedGenericArguments,
    ) {
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EmitMode {
    Value,
    Check,
    Plan,
    // Suppress output while retaining the normal value path's effects and repair.
    Discard,
}

impl EmitMode {
    fn omits_values(self) -> bool {
        matches!(self, Self::Check | Self::Discard)
    }
}

struct Emitter<'a> {
    context: &'a Context,
    next_ident: usize,
    mode: EmitMode,
    rule_output: &'a syn::Type,
    scope: usize,
    gates: &'a [&'a syn::Attribute],
}

#[derive(Default)]
struct SequenceCode {
    parse: Vec<TokenStream>,
    slots: Vec<TokenStream>,
    prepare: Vec<TokenStream>,
    unpack: Vec<TokenStream>,
    jobs: Vec<Ident>,
    single_plan: Option<Ident>,
}

impl Emitter<'_> {
    fn local(&mut self, prefix: &str) -> Ident {
        let id = self.next_ident;
        self.next_ident += 1;
        format_ident!("__parse_it_{}_{}", prefix, id, span = Span::mixed_site())
    }

    fn arena(&self) -> TokenStream {
        let memos = &self.context.memos;
        quote!(&#memos.__derivation_arena)
    }

    fn node_in(
        &mut self,
        mode: EmitMode,
        node: &Node,
        state: &Ident,
        strict_first: bool,
    ) -> TokenStream {
        let previous = std::mem::replace(&mut self.mode, mode);
        let body = self.node(node, state, strict_first);
        self.mode = previous;
        body
    }

    fn node(&mut self, node: &Node, state: &Ident, strict_first: bool) -> TokenStream {
        if self.mode == EmitMode::Plan && node.captures.is_empty() {
            return self.node_in(EmitMode::Discard, node, state, strict_first);
        }
        let runtime = &self.context.crate_name;
        let span = node.span;
        let checking = self.mode == EmitMode::Check;
        let planning = self.mode == EmitMode::Plan;
        let silent = self.mode.omits_values() || node.captures.is_empty();
        match &node.kind {
            Kind::Empty => quote_spanned! {span=> Ok::<(), #runtime::Failure>(()) },
            Kind::End => quote_spanned! {span=> #state.end() },
            Kind::Cut => quote_spanned! {span=> { #state.cut(); Ok::<(), #runtime::Failure>(()) } },
            Kind::Terminal(terminal) => {
                let call = terminal.emit(state, runtime, span, silent);
                if planning {
                    let arena = self.arena();
                    quote!(#call.map(|value| #runtime::memo::Derivation::copied(#arena, value)))
                } else {
                    call
                }
            }
            Kind::Expect {
                site,
                terminal,
                strategy,
            } => {
                let fork = self.local("expect");
                let body = terminal.emit(&fork, runtime, span, true);
                let expected = match terminal {
                    Terminal::Character(ch) => quote!(#runtime::Expected::Char(#ch)),
                    Terminal::Literal(lit) => quote!(#runtime::Expected::Literal(#lit.into())),
                    _ => unreachable!("expect is elaborated from a literal"),
                };
                let strategy = match strategy {
                    RepairStrategy::Insert => quote!(Insert),
                    RepairStrategy::Delete => quote!(Delete),
                    RepairStrategy::Replace => quote!(Replace),
                };
                quote_spanned! {span=>
                    #state.expect(#site, #runtime::parser::RepairStrategy::#strategy, || #expected, |#fork| #body)
                }
            }
            Kind::Call(rule, arguments) => {
                let function = rule_function(*rule, checking);
                let memos = &self.context.memos;
                let values = (0..arguments.len())
                    .map(|_| self.local("arg"))
                    .collect::<Vec<_>>();
                let args = arguments
                    .iter()
                    .map(|expr| self.context.with_effects(state, quote!(#expr)));
                let materialize =
                    (self.context.deferred[rule.0] && self.mode == EmitMode::Value && !silent)
                        .then(|| quote!(.map(|value| value.build())));
                let call = quote_spanned! {span=> {
                    #(let #values = #args;)*
                    #function(#state, #memos #(, #values)*) #materialize
                }};
                discard(call, silent && !checking)
            }
            Kind::External(id) => {
                let external = &self.context.externals[id.0];
                let function = self.context.external_path(*id, self.scope);
                let consumes = external.consumes;
                let callback = if external.output.is_some() {
                    let output = output_alias(&external.name);
                    quote!(|input| -> Result<#output<'src>, #runtime::Failure> { #function(input) })
                } else {
                    quote!(|input| #function(input))
                };
                discard(
                    quote_spanned! {span=> #state.external(#consumes, #callback) },
                    silent,
                )
            }
            Kind::Sequence(parts) => self.sequence(parts, state, span),
            Kind::Choice { id, branches } => {
                let fork = self.local("fork");
                let heads = if self.context.optimize && branches.len() > 1 {
                    disjoint_literal_heads(branches)
                } else {
                    None
                };
                let alternatives = branches
                    .iter()
                    .map(|branch| self.node(branch, &fork, true))
                    .collect::<Vec<_>>();
                if let Some(heads) = heads {
                    emit_dispatch(
                        state,
                        &fork,
                        *id,
                        &alternatives,
                        &heads,
                        strict_first,
                        runtime,
                    )
                } else {
                    emit_choice(state, &fork, *id, &alternatives, strict_first)
                }
            }
            Kind::Repeat { body, bounds } => {
                let fork = self.local("repeat");
                let body = self.node(body, &fork, true);
                let method = if silent {
                    generated("repeat_unit")
                } else {
                    generated("repeat")
                };
                let repeat = match bounds {
                    Bounds::Optional => discard(
                        quote_spanned! {span=> #state.optional(|#fork| #body) },
                        silent,
                    ),
                    Bounds::Unbounded(minimum) => {
                        quote_spanned! {span=> #state.#method(#minimum, None, |#fork| #body) }
                    }
                    Bounds::Bounded {
                        min,
                        max: Some(max),
                    } => {
                        let lower = self.local("lower");
                        let upper = self.local("upper");
                        let min = self.context.with_effects(state, quote!(#min));
                        let max = self.context.with_effects(state, quote!(#max));
                        quote_spanned! {span=> {
                            let #lower = #min;
                            let #upper = #max;
                            #state.#method(#lower, Some(#upper), |#fork| #body)
                        }}
                    }
                    Bounds::Bounded { min, max: None } => {
                        let count = self.local("count");
                        let min = self.context.with_effects(state, quote!(#min));
                        quote_spanned! {span=> {
                            let #count = #min;
                            #state.#method(#count, Some(#count), |#fork| #body)
                        }}
                    }
                };
                if planning {
                    let arena = self.arena();
                    let build = if matches!(bounds, Bounds::Optional) {
                        quote!(optional)
                    } else {
                        quote!(repeated)
                    };
                    quote!(#repeat.map(|children| #runtime::memo::Derivation::#build(#arena, children)))
                } else {
                    repeat
                }
            }
            Kind::Lookahead { body, positive } => {
                let fork = self.local("lookahead");
                let body = self.node(body, &fork, true);
                let method = if *positive {
                    generated("look_ahead")
                } else {
                    generated("look_ahead_not")
                };
                quote_spanned! {span=> #state.#method(|#fork| #body) }
            }
            Kind::List {
                item,
                separator,
                required,
                trailing,
            } => {
                let item_state = self.local("item");
                let separator_state = self.local("separator");
                let item = self.node(item, &item_state, true);
                let separator = self.node(separator, &separator_state, true);
                let method = if silent {
                    generated("separated_unit")
                } else {
                    generated("separated")
                };
                let list = quote_spanned! {span=>
                    #state.#method(#required, #trailing, |#item_state| #item, |#separator_state| #separator)
                };
                if planning {
                    let arena = self.arena();
                    quote!(#list.map(|items| #runtime::memo::Derivation::repeated(#arena, items)))
                } else {
                    list
                }
            }
            Kind::WithSpan { body, lexeme } => {
                if self.mode.omits_values() {
                    return self.node(body, state, true);
                }
                let start = self.local("start");
                let value = self.local("spanned_value");
                let range = self.local("range");
                let has_value = !body.captures.is_empty();
                let body = self.node(body, state, true);
                let arena = self.arena();
                let wrapped = if *lexeme {
                    let slice = quote!(#state.source().get(#range.start..#range.end).expect("valid parser span"));
                    if planning {
                        quote!(#runtime::memo::Derivation::copied(#arena, #slice))
                    } else {
                        slice
                    }
                } else if planning && has_value {
                    quote!(#value.map(#arena, move |value| #runtime::Spanned { value, span: #range }))
                } else if planning {
                    quote!(#runtime::memo::Derivation::copied(#arena, #runtime::Spanned { value: (), span: #range }))
                } else {
                    quote!(#runtime::Spanned { value: #value, span: #range })
                };
                quote_spanned! {span=> (|| {
                    let #start = #state.cursor();
                    let #value = #body?;
                    let #range = #state.span_since(#start);
                    Ok::<_, #runtime::Failure>(#wrapped)
                })()}
            }
            Kind::Argument {
                body,
                placed,
                constraint,
            } => {
                let matched = if let Some((origin, output)) =
                    placed.as_ref().filter(|(origin, _)| *origin != self.scope)
                {
                    let mode = if node.captures.is_empty() && !self.mode.omits_values() {
                        EmitMode::Discard
                    } else {
                        self.mode
                    };
                    self.scoped_argument(body, state, *origin, output, mode)
                } else {
                    self.node(body, state, strict_first)
                };
                if let Some(constraint) = constraint.as_ref().filter(|_| !silent) {
                    let ty = if planning {
                        quote!(#runtime::memo::Derivation<'src, #constraint>)
                    } else {
                        quote!(#constraint)
                    };
                    quote_spanned!(span=> (|| {
                        let value: #ty = #matched?;
                        Ok::<_, #runtime::Failure>(value)
                    })())
                } else {
                    matched
                }
            }
            Kind::Bind(body) => self.node(body, state, true),
            Kind::Erase(body) => self.node_in(
                if checking {
                    EmitMode::Check
                } else {
                    EmitMode::Discard
                },
                body,
                state,
                true,
            ),
            Kind::Construct(action) => self.construct(action, state, span),
        }
    }

    fn scoped_argument(
        &self,
        body: &Node,
        state: &Ident,
        origin: usize,
        output: &syn::Type,
        mode: EmitMode,
    ) -> TokenStream {
        let context = self.context;
        let id = context.fragment_count.get();
        context.fragment_count.set(id + 1);
        let name = format_ident!("__parse_it_fragment_{id}", span = Span::mixed_site());
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let memos = &context.memos;
        let (lifetimes, state_type) = context.parser_state();
        let result = match mode {
            EmitMode::Check | EmitMode::Discard => quote!(()),
            EmitMode::Value => quote!(#output),
            EmitMode::Plan => quote!(#runtime::memo::Derivation<'src, #output>),
        };
        let input = generated("__parse_it_fragment_input");
        let matched = Emitter {
            context,
            next_ident: 0,
            mode,
            rule_output: output,
            scope: origin,
            gates: self.gates,
        }
        .node(body, &input, true);
        let gates = self.gates;
        context.fragments.borrow_mut().push(Fragment {
            scope: origin,
            name: name.clone(),
            gates: gates.iter().map(|gate| (*gate).clone()).collect(),
            declaration: quote! {
                #(#gates)*
                #[inline]
                pub(crate) fn #name<#lifetimes>(#input: &mut #state_type, #memos: &#memo_type<'src>)
                    -> ::std::result::Result<#result, #runtime::Failure>
                { #matched }
            },
        });
        quote!(#name(#state, #memos))
    }

    fn sequence(&mut self, parts: &[Node], state: &Ident, span: Span) -> TokenStream {
        if self.mode == EmitMode::Plan {
            if let [part] = parts {
                return self.node(part, state, true);
            }
        }
        let runtime = &self.context.crate_name;
        let mut code = self.sequence_parts(parts, state, None, self.mode == EmitMode::Value, false);
        if self.mode == EmitMode::Plan && code.slots.len() == 1 {
            if let Some(plan) = code.single_plan {
                let parse = code.parse;
                return quote_spanned!(span=> (|| { #(#parse)* Ok::<_, #runtime::Failure>(#plan) })());
            }
        }
        let value = materialize(std::mem::take(&mut code.slots));
        let output = if self.mode == EmitMode::Plan {
            value
        } else {
            quote!(Ok::<_, #runtime::Failure>(#value))
        };
        self.finish_sequence(code, span, None, TokenStream::new(), output)
    }

    fn sequence_parts(
        &mut self,
        parts: &[Node],
        state: &Ident,
        construction: Option<&Construction>,
        materialize_values: bool,
        bind_action_names: bool,
    ) -> SequenceCode {
        let runtime = &self.context.crate_name;
        let planning = self.mode == EmitMode::Plan;
        let mut code = SequenceCode {
            parse: Vec::with_capacity(parts.len()),
            ..Default::default()
        };
        let mut shadowed = crate::hash::HashSet::default();
        if materialize_values {
            let mut seen = crate::hash::HashSet::default();
            for name in parts.iter().flat_map(|part| part.captures.names()) {
                if !seen.insert(name.clone()) {
                    shadowed.insert(name);
                }
            }
        }
        for (part, demand) in parts.iter().zip(sequence_demands(parts, construction)) {
            let mode = match self.mode {
                EmitMode::Plan if demand.output => EmitMode::Plan,
                EmitMode::Plan | EmitMode::Discard if !demand.recognition => EmitMode::Discard,
                EmitMode::Check if !demand.recognition => EmitMode::Check,
                _ => EmitMode::Value,
            };
            let child = self.node_in(mode, part, state, true);
            let width = part.captures.len();
            if mode == EmitMode::Plan {
                debug_assert!(
                    !demand.recognition,
                    "overlapping demand requires eager execution"
                );
                let plan = self.local("part");
                let slot = self.local("slot");
                let job = self.local("job");
                code.parse.push(quote!(let #plan = #child?;));
                code.prepare.push(quote!(let (#slot, #job) = #plan.job();));
                if width == 1 {
                    code.single_plan = Some(plan);
                    code.slots.push(quote!(#slot.take()));
                } else {
                    let values = (0..width).map(|_| self.local("field")).collect::<Vec<_>>();
                    code.slots.extend(values.iter().map(|value| quote!(#value)));
                    let pattern = materialize(values.iter().map(|value| quote!(#value)).collect());
                    code.unpack.push(quote!(let #pattern = #slot.take();));
                }
                code.jobs.push(job);
                continue;
            }
            if planning {
                // The action addresses the original slots. Undemanded slots
                // need no value or type in the continuation.
                code.slots.extend((0..width).map(|_| quote!(())));
            }
            if mode.omits_values() || width == 0 {
                code.parse.push(quote!(#child?;));
                continue;
            }
            let boundary = [&demand.predicate, &demand.action];
            let scope = SequenceScope {
                materialize: materialize_values && !planning,
                later: &demand.later,
                boundary: &boundary[..if materialize_values && !planning {
                    0
                } else if bind_action_names && !planning {
                    2
                } else {
                    1
                }],
                shadowed: &shadowed,
            };
            let storage = (0..width).map(|_| self.local("value")).collect();
            let captured = part.captures.bind_sequence(storage, &scope, runtime);
            let pattern = captured.pattern;
            let setup = captured.setup;
            code.parse.push(quote! { let #pattern = #child?; #setup });
            code.slots.extend(captured.values);
        }
        code
    }

    fn construct(&mut self, construction: &Construction, state: &Ident, span: Span) -> TokenStream {
        let runtime = &self.context.crate_name;
        let Kind::Sequence(parts) = &construction.body.kind else {
            unreachable!("an action is attached to a production sequence");
        };
        let checking = self.mode == EmitMode::Check;
        let planning = self.mode == EmitMode::Plan;
        if planning
            && construction.predicate.is_none()
            && construction.body.captures.len() == 1
            && matches!(construction.action.as_ref(), syn::Expr::Path(expr) if expr.path.is_ident(&crate::utils::capture_ident()))
        {
            return self.node(&construction.body, state, true);
        }
        let needs_action = !checking || construction.fallible || construction.recognition_action;
        let (uses_aggregate, used_names) = if needs_action {
            construction.capture_reads()
        } else if let Some(predicate) = &construction.predicate {
            (predicate.uses_aggregate, predicate.used_names.clone())
        } else {
            return self.node(&construction.body, state, true);
        };
        let mut code = self.sequence_parts(
            parts,
            state,
            Some(construction),
            uses_aggregate,
            needs_action,
        );
        let start = self.local("action_start");
        let checkpoint = (construction.predicate.is_some() || construction.fallible)
            .then(|| quote!(let #start = #state.cursor();));
        let bind = (planning || uses_aggregate).then(|| {
            let matched = self.local("matched");
            let aggregate = materialize(std::mem::take(&mut code.slots));
            let names = if planning {
                &construction.used_names
            } else {
                &used_names
            };
            let bind =
                construction
                    .body
                    .captures
                    .bind_action(&matched, uses_aggregate, names, runtime);
            quote!(let #matched = #aggregate; #bind)
        });
        let verify = construction.predicate.as_ref().map(|predicate| {
            let expression = &predicate.expression;
            let test = self.context.with_effects(state, quote!((|| #expression)()));
            quote! {
                if !(#test) {
                    return Err(#state.reject_predicate(#start));
                }
            }
        });
        let action = &construction.action;
        if planning {
            let build = quote!({ #bind (|| #action)() });
            return self.finish_sequence(code, span, checkpoint, quote!(#verify), build);
        }
        let action = self.context.with_effects(state, quote!((|| #action)()));
        let build = if construction.fallible {
            quote! { #action.map_err(|error| #runtime::Failure::semantic(#state.span_since(#start), error)) }
        } else {
            quote!(Ok::<_, #runtime::Failure>(#action))
        };
        let build = if checking {
            let output = self.rule_output;
            let evaluate = needs_action.then(|| quote!(let _: #output = #build?;));
            quote!(#evaluate Ok::<(), #runtime::Failure>(()))
        } else {
            build
        };
        self.finish_sequence(code, span, checkpoint, quote!(#bind #verify), build)
    }

    fn finish_sequence(
        &mut self,
        code: SequenceCode,
        span: Span,
        checkpoint: Option<TokenStream>,
        after_parse: TokenStream,
        output: TokenStream,
    ) -> TokenStream {
        let SequenceCode {
            parse,
            prepare,
            unpack,
            mut jobs,
            ..
        } = code;
        let output = if self.mode == EmitMode::Plan {
            let runtime = &self.context.crate_name;
            let arena = self.arena();
            let tasks = self.local("tasks");
            let finish = self.local("finish");
            jobs.reverse();
            quote! {
                Ok::<_, #runtime::Failure>(#runtime::memo::Derivation::new(
                    #arena,
                    move |#tasks, #finish| {
                        #(#prepare)*
                        #tasks.finish(move || {
                            #(#unpack)*
                            #finish.store(#output);
                        });
                        #(#tasks.push(#jobs);)*
                    },
                ))
            }
        } else {
            output
        };
        quote_spanned! {span=> (|| {
            #checkpoint
            #(#parse)*
            #after_parse
            #output
        })()}
    }

    fn iterate(&mut self, rule: &Rule, state: &Ident) -> TokenStream {
        let Kind::Choice { id, branches } = &rule.body.kind else {
            unreachable!()
        };
        let runtime = &self.context.crate_name;
        let branch_state = self.local("seed");
        let seed_branches = branches[rule.iterative_prefix..]
            .iter()
            .map(|branch| self.node(branch, &branch_state, true))
            .collect::<Vec<_>>();
        let seed = emit_choice(state, &branch_state, *id, &seed_branches, true);
        let fork = self.local("extension");
        let mut suffixes = Vec::new();

        if self.mode == EmitMode::Check {
            for branch in &branches[..rule.iterative_prefix] {
                let (_, suffix) = branch
                    .iterative_suffix(rule.id)
                    .expect("validated iterative rule");
                suffixes.push(self.sequence(suffix, &fork, branch.span));
            }
            let suffix = emit_choice(state, &fork, *id, &suffixes, true);
            return quote! { (|| {
                #seed?;
                loop {
                    if let Err(failure) = #suffix {
                        #state.finish_growth(failure)?;
                        break;
                    }
                }
                Ok::<(), #runtime::Failure>(())
            })() };
        }

        let accumulator = self.local("accumulator");
        let choice_type = self.local("Suffix");
        let mut variant_names = Vec::new();
        let mut variant_types = Vec::new();
        let mut extensions = Vec::new();
        for (i, branch) in branches[..rule.iterative_prefix].iter().enumerate() {
            let (action, suffix) = branch
                .iterative_suffix(rule.id)
                .expect("validated iterative rule");
            let variant = format_ident!("Branch{}", i, span = Span::mixed_site());
            let ty = format_ident!("T{}", i, span = Span::mixed_site());
            let body = self.sequence(suffix, &fork, branch.span);
            suffixes.push(quote! { #body.map(#choice_type::#variant) });
            let width = action.body.captures.len() - 1;
            let rhs = (0..width)
                .map(|_| {
                    let name = self.local("rhs");
                    quote!(#name)
                })
                .collect::<Vec<_>>();
            let pattern = materialize(rhs.clone());
            let mut slots = vec![quote!(#accumulator)];
            slots.extend(rhs);
            let matched = self.local("matched_extension");
            let values = materialize(slots);
            let bind = action.body.captures.bind_action(
                &matched,
                action.uses_aggregate,
                &action.used_names,
                runtime,
            );
            let build = &action.action;
            let build = self.context.with_effects(state, quote!((|| #build)()));
            extensions.push(quote_spanned! {branch.span=>
                Ok(#choice_type::#variant(#pattern)) => {
                    let #matched = #values;
                    #bind
                    #[allow(clippy::redundant_closure_call)]
                    let next = #build;
                    #accumulator = next;
                }
            });
            variant_names.push(variant);
            variant_types.push(ty);
        }
        let suffix = emit_choice(state, &fork, *id, &suffixes, true);
        quote! { (|| {
            enum #choice_type<#(#variant_types),*> {
                #(#variant_names(#variant_types)),*
            }
            let mut #accumulator = #seed?;
            loop {
                match #suffix {
                    #(#extensions)*
                    Err(failure) => {
                        #state.finish_growth(failure)?;
                        break;
                    }
                }
            }
            Ok::<_, #runtime::Failure>(#accumulator)
        })() }
    }
}

impl Terminal {
    fn emit(&self, state: &Ident, runtime: &TokenStream, span: Span, silent: bool) -> TokenStream {
        let call = match self {
            Self::Character(literal) => quote_spanned! {span=> #state.parse_char(#literal) },
            Self::Literal(literal) => quote_spanned! {span=> #state.parse_str(#literal) },
            Self::Typed(ty) => quote_spanned! {span=> #state.parse_type::<#ty>() },
            Self::Pattern(pattern, names) => {
                let original = pattern;
                let mut pattern = pattern.clone();
                if silent {
                    RemoveBindings.visit_pat_mut(&mut pattern);
                }
                let fields = if silent {
                    quote!(())
                } else {
                    materialize(names.iter().map(|name| quote!(#name)).collect())
                };
                quote_spanned! {span=>
                    #state.parse_pattern(::std::stringify!(#original), |token| match *token {
                        #pattern => Some(#fields),
                        _ => None,
                    })
                }
            }
        };
        discard(
            quote_spanned! {span=> #call.map_err(#runtime::Failure::from) },
            silent,
        )
    }
}

fn emit_choice(
    state: &Ident,
    fork: &Ident,
    boundary: u32,
    branches: &[TokenStream],
    strict_first: bool,
) -> TokenStream {
    if let [branch] = branches {
        return quote!(#state.choose_one(#boundary, |#fork| #branch));
    }
    let index = generated("__parse_it_choice_index");
    let count = branches.len();
    let indices = 0..count;
    quote! {
        #state.choose(#boundary, #count, #strict_first, |#fork, #index| match #index {
            #(#indices => #branches,)*
            _ => ::std::unreachable!(),
        })
    }
}

fn emit_dispatch(
    state: &Ident,
    fork: &Ident,
    boundary: u32,
    branches: &[TokenStream],
    heads: &[&Terminal],
    strict_first: bool,
    runtime: &TokenStream,
) -> TokenStream {
    let mut patterns = Vec::with_capacity(heads.len());
    let mut expectations = Vec::with_capacity(heads.len());
    for head in heads {
        match head {
            Terminal::Character(ch) => {
                patterns.push(syn::LitStr::new(&ch.value().to_string(), ch.span()));
                expectations.push(quote!(#runtime::parser::LiteralHead::Character(#ch)));
            }
            Terminal::Literal(text) => {
                patterns.push(text.clone());
                expectations.push(quote!(#runtime::parser::LiteralHead::Literal(#text)));
            }
            _ => unreachable!("only literal heads are dispatched"),
        }
    }
    let index = generated("__parse_it_choice_index");
    let indices = 0..branches.len();
    let targets = indices.clone();
    quote! {
        #state.choose_literal(#boundary, &[#(#expectations),*], #strict_first,
            |lexeme| match lexeme {
                #(#patterns => Some(#targets),)*
                _ => None,
            },
            |#fork, #index| match #index {
                #(#indices => #branches,)*
                _ => ::std::unreachable!(),
            }
        )
    }
}

fn discard(expression: TokenStream, silent: bool) -> TokenStream {
    if silent {
        quote!(#expression.map(|_| ()))
    } else {
        expression
    }
}

struct RemoveBindings;

impl VisitMut for RemoveBindings {
    fn visit_pat_mut(&mut self, pattern: &mut syn::Pat) {
        if let syn::Pat::Ident(binding) = pattern {
            *pattern = match binding.subpat.take() {
                Some((_, mut inner)) => {
                    self.visit_pat_mut(&mut inner);
                    *inner
                }
                None => syn::parse_quote!(_),
            };
        } else {
            syn::visit_mut::visit_pat_mut(self, pattern);
        }
    }
}
