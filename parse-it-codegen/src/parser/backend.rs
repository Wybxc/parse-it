use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{visit_mut::VisitMut, Ident};

use crate::syntax::{Recovery, RepairStrategy};

use super::{
    capture::{generated, materialize, References},
    core::{Bounds, Construction, EnvironmentSpec, Grammar, Kind, Node, Rule, RuleId, Terminal},
    summary::disjoint_literal_heads,
};

struct Context {
    crate_name: TokenStream,
    debug: bool,
    optimize: bool,
    memo_type: Ident,
    memos: Ident,
    externals: Vec<crate::syntax::External>,
    environment: EnvironmentSpec,
    recursion_groups: Vec<Vec<RuleId>>,
}

impl Context {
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
        if self.environment.active() {
            let name = generated("__ParseItEnvironment");
            (
                quote!('src, 'env),
                quote!(#runtime::ParserState<'src, Lexer, #name<'env>>),
            )
        } else {
            (quote!('src), quote!(#runtime::ParserState<'src, Lexer>))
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
        let context = Context {
            crate_name: self.crate_name,
            debug: self.debug,
            optimize: self.optimize && !self.environment.transactional(),
            memo_type: generated("__ParseItMemos"),
            memos: generated("__parse_it_memos"),
            externals: self.externals,
            environment: self.environment,
            recursion_groups: self.recursion_groups,
        };
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let fields = self.rules.iter().map(|rule| {
            let emit = memo_field(rule.id, false);
            let check = memo_field(rule.id, true);
            if rule.left_recursive && rule.iterative_prefix == 0 {
                let output = &rule.output;
                let table = if rule.recursion_group.is_some() {
                    quote!(GroupMemo)
                } else {
                    quote!(ParserMemo)
                };
                quote! { #emit: #runtime::memo::#table<#output>, #check: #runtime::memo::#table<()>, }
            } else {
                let (emit_cache, check_cache) = rule.memo_failures;
                let emit = emit_cache.then(|| quote!(#emit: #runtime::memo::FailureMemo,));
                let check = check_cache.then(|| quote!(#check: #runtime::memo::FailureMemo,));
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
        let items = self.items;
        let warnings = self.lint_warnings;
        let rules = self.rules.iter().map(|rule| rule.emit(&context));
        Ok(quote! {
            #[allow(non_snake_case, unused_parens, clippy::double_parens, clippy::redundant_closure)]
            #(#attrs)*
            mod #module {
                #(#items)*
                #warnings
                #environment
                #[derive(Default)]
                struct #memo_type<'src> {
                    source: ::std::marker::PhantomData<&'src str>,
                    #(#fields)*
                    #(#groups,)*
                }
                #(#rules)*
            }
        })
    }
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
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let name = &self.name;
        let vis = &self.vis;
        let output = &self.output;
        let emit = self.method(context, false);
        let check = self.method(context, true);
        if matches!(vis, syn::Visibility::Inherited) {
            return quote!(#emit #check);
        }
        let parse_rule = rule_function(self.id, false);
        let check_rule = rule_function(self.id, true);
        if context.environment.active() {
            let methods = self.managed_methods(context, &parse_rule, &check_rule);
            return quote! {
                #emit
                #check
                #[derive(Debug, Default, Clone, Copy)]
                #vis struct #name { _entry: () }
                impl #name { #methods }
            };
        }
        if !self.parameters.is_empty() {
            let parameters = self.parameter_declarations();
            let names = self
                .parameters
                .iter()
                .map(|parameter| &parameter.name)
                .collect::<Vec<_>>();
            return quote! {
                #emit
                #check

                #[derive(Debug, Default, Clone, Copy)]
                #vis struct #name { _entry: () }

                impl #name {
                    #vis fn parse<'src>(&self, source: &'src str, #(#parameters),*)
                        -> Result<#output, #runtime::Error>
                    {
                        let mut input = #runtime::ParserState::new(source);
                        let memos = #memo_type::default();
                        let output = #parse_rule(&mut input, &memos #(, #names)*)
                            .map_err(#runtime::Failure::into_error)?;
                        input.require_end()?;
                        Ok(output)
                    }

                    #vis fn parse_syntax<'src>(&self, source: &'src str, #(#parameters),*)
                        -> #runtime::SyntaxTree<'src>
                    {
                        let input = #runtime::ParserState::new(source);
                        let memos = #memo_type::default();
                        input.syntax_to_end_once(|input| #parse_rule(input, &memos #(, #names)*))
                    }

                    #vis fn check<'src>(&self, source: &'src str, #(#parameters),*)
                        -> Result<(), #runtime::Error>
                    {
                        let mut input = #runtime::ParserState::new(source);
                        let memos = #memo_type::default();
                        #check_rule(&mut input, &memos #(, #names)*)
                            .map_err(#runtime::Failure::into_error)?;
                        input.require_end()
                    }
                }
            };
        }
        quote! {
            #emit
            #check

            #[derive(Debug, Default, Clone, Copy)]
            #vis struct #name { _entry: () }

            impl #runtime::ParseIt for #name {
                type Lexer = Lexer;
                type Output<'src> = #output;

                fn parse_stream<'src>(
                    &self,
                    state: &mut #runtime::ParserState<'src, Lexer>
                ) -> ::std::result::Result<Self::Output<'src>, #runtime::Error> {
                    let memos = #memo_type::default();
                    #parse_rule(state, &memos).map_err(#runtime::Failure::into_error)
                }

                fn check(&self, input: &str) -> ::std::result::Result<(), #runtime::Error> {
                    let mut state = #runtime::ParserState::new(input);
                    let memos = #memo_type::default();
                    #check_rule(&mut state, &memos).map_err(#runtime::Failure::into_error)?;
                    state.require_end()
                }
            }
        }
    }

    fn managed_methods(
        &self,
        context: &Context,
        parse_rule: &Ident,
        check_rule: &Ident,
    ) -> TokenStream {
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let env_type = generated("__ParseItEnvironment");
        let vis = &self.vis;
        let output = &self.output;
        let env = context.environment;
        let suffix = match (env.context, env.state, env.recognition) {
            (true, false, false) => "_context",
            (false, true, false) => "_state",
            (false, false, true) => "_recognition",
            _ => "",
        };
        let parse = format_ident!("parse_with{}", suffix);
        let check = format_ident!("check_with{}", suffix);
        let recover = format_ident!("parse_recovering_with{}", suffix);
        let syntax = format_ident!("parse_syntax_with{}", suffix);
        let mut bindings = Vec::new();
        let mut parameters = Vec::new();
        let mut arguments = Vec::new();
        for (enabled, key, ty, mutable) in [
            (env.context, "context", "Context", false),
            (env.state, "state", "State", true),
            (env.recognition, "recognition", "RecognitionState", true),
        ] {
            let name = generated(key);
            if enabled {
                let ty = Ident::new(ty, Span::call_site());
                parameters.push(if mutable {
                    quote!(#name: &mut #ty)
                } else {
                    quote!(#name: &#ty)
                });
                arguments.push(quote!(#name));
            } else if mutable {
                bindings.push(quote!(let mut #name = ();));
                arguments.push(quote!(&mut #name));
            } else {
                arguments.push(quote!(&()));
            }
        }
        let setup = quote! {
            #(#bindings)*
            let environment = #env_type::new(#(#arguments),*);
            let mut input = #runtime::ParserState::with_environment(source, Default::default(), environment);
            let memos = #memo_type::default();
        };
        let args = self.parameter_declarations();
        let names = self
            .parameters
            .iter()
            .map(|parameter| &parameter.name)
            .collect::<Vec<_>>();
        let syntax_driver = if args.is_empty() {
            quote!(syntax_to_end)
        } else {
            quote!(syntax_to_end_once)
        };
        let recovery_method = args.is_empty().then(|| {
            quote! {
                #vis fn #recover<'src>(&self, source: &'src str #(, #parameters)*)
                    -> #runtime::ParseReport<#output>
                {
                    #setup
                    input.recover_to_end(|input| #parse_rule(input, &memos))
                }
            }
        });
        quote! {
            #vis fn #parse<'src>(&self, source: &'src str #(, #parameters)* #(, #args)*)
                -> Result<#output, #runtime::Error>
            {
                #setup
                input.parse_to_end(|input| #parse_rule(input, &memos #(, #names)*))
            }

            #vis fn #check<'src>(&self, source: &'src str #(, #parameters)* #(, #args)*)
                -> Result<(), #runtime::Error>
            {
                #setup
                input.check_to_end(|input| #check_rule(input, &memos #(, #names)*))
            }

            #vis fn #syntax<'src>(&self, source: &'src str #(, #parameters)* #(, #args)*)
                -> #runtime::SyntaxTree<'src>
            {
                #setup
                input.#syntax_driver(|input| #parse_rule(input, &memos #(, #names)*))
            }

            #recovery_method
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
        let memo_type = &context.memo_type;
        let memos = &context.memos;
        let name = &self.name;
        let state = generated("__parse_it_state");
        let method = rule_function(self.id, checking);
        let parameters = self.parameter_declarations();
        let (lifetimes, state_type) = context.parser_state();
        let output = if checking {
            quote!(())
        } else {
            let output = &self.output;
            quote!(#output)
        };
        let mut emitter = Emitter {
            context,
            next_ident: 0,
            checking,
            rule_output: &self.output,
        };
        let parser = if self.iterative_prefix != 0
            && checking
            && context.environment.recognition
            && self.body.constructs_recognition()
        {
            let parse_rule = rule_function(self.id, false);
            return quote! {
                fn #method<#lifetimes>(#state: &mut #state_type, #memos: &#memo_type<'src>)
                    -> Result<(), #runtime::Failure>
                {
                    #parse_rule(#state, #memos).map(|_| ())
                }
            };
        } else if self.iterative_prefix != 0 {
            emitter.iterate(self, &state)
        } else {
            emitter.node(&self.body, &state, !self.left_recursive)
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
            let candidate = candidate_function(self.id, checking);
            candidate_declaration = quote! {
                fn #candidate<#lifetimes>(#state: &mut #state_type, #memos: &#memo_type<'src>)
                    -> Result<#output, #runtime::Failure>
                {
                    #parser
                }
            };
            let group_field = group_field(group, checking);
            let table = memo_field(self.id, checking);
            let members = &context.recursion_groups[group];
            let len = members.len();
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
        } else if self.left_recursive && self.iterative_prefix == 0 {
            let field = memo_field(self.id, checking);
            quote! { #memos.#field.parse(#state, #recovery_point, |#state| #parser, #recover) }
        } else {
            quote! { #state.rule(#recovery_point, |#state| #parser, #recover) }
        };
        let memo_failures = if checking {
            self.memo_failures.1
        } else {
            self.memo_failures.0
        };
        let parse = if memo_failures {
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
        let trace = if context.debug {
            quote! {
                ::std::eprintln!("{} at byte {}: {}", ::std::stringify!(#name), #state.offset(),
                    if result.is_ok() { "matched" } else { "failed" });
            }
        } else {
            TokenStream::new()
        };
        quote! {
            #candidate_declaration
            fn #method<#lifetimes>(
                #state: &mut #state_type,
                #memos: &#memo_type<'src>,
                #(#parameters,)*
            ) -> ::std::result::Result<#output, #runtime::Failure> {
                let result = #state.syntax_rule(::std::stringify!(#name), |#state| #parse);
                #trace
                result
            }
        }
    }
}

struct Emitter<'a> {
    context: &'a Context,
    next_ident: usize,
    checking: bool,
    rule_output: &'a syn::Type,
}

impl Emitter<'_> {
    fn local(&mut self, prefix: &str) -> Ident {
        let id = self.next_ident;
        self.next_ident += 1;
        format_ident!("__parse_it_{}_{}", prefix, id, span = Span::mixed_site())
    }

    fn node(&mut self, node: &Node, state: &Ident, strict_first: bool) -> TokenStream {
        let runtime = &self.context.crate_name;
        let span = node.span;
        let silent = self.checking || node.captures.is_empty();
        match &node.kind {
            Kind::Empty => quote_spanned! {span=> Ok::<(), #runtime::Failure>(()) },
            Kind::End => quote_spanned! {span=> #state.end() },
            Kind::Cut => quote_spanned! {span=> { #state.cut(); Ok::<(), #runtime::Failure>(()) } },
            Kind::Terminal(terminal) => terminal.emit(state, runtime, span, silent),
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
                let function = rule_function(*rule, self.checking);
                let memos = &self.context.memos;
                let values = (0..arguments.len())
                    .map(|_| self.local("arg"))
                    .collect::<Vec<_>>();
                let args = arguments
                    .iter()
                    .map(|expr| self.context.with_effects(state, quote!(#expr)));
                let call = quote_spanned! {span=> {
                    #(let #values = #args;)*
                    #function(#state, #memos #(, #values)*)
                }};
                discard(call, silent && !self.checking)
            }
            Kind::External(id) => {
                let external = &self.context.externals[id.0];
                let function = &external.function;
                let consumes = external.consumes;
                let callback = if let Some(output) = &external.output {
                    quote!(|input| -> Result<#output, #runtime::Failure> { #function(input) })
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
                match bounds {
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
                quote_spanned! {span=>
                    #state.#method(#required, #trailing, |#item_state| #item, |#separator_state| #separator)
                }
            }
            Kind::WithSpan { body, lexeme } => {
                if self.checking {
                    return self.node(body, state, true);
                }
                let start = self.local("start");
                let value = self.local("spanned_value");
                let range = self.local("range");
                let body = self.node(body, state, true);
                let wrapped = if *lexeme {
                    quote!(#state.source().get(#range.start..#range.end).expect("valid parser span"))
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
            Kind::Bind(body) => self.node(body, state, true),
            Kind::Construct(action) => self.construct(action, state, span),
        }
    }

    fn sequence(&mut self, parts: &[Node], state: &Ident, span: Span) -> TokenStream {
        let runtime = &self.context.crate_name;
        let mut bindings = Vec::with_capacity(parts.len());
        let mut slots = Vec::new();
        let mut later = References::default();
        let mut live_after = Vec::with_capacity(parts.len());
        for part in parts.iter().rev() {
            live_after.push(later.clone());
            part.runtime_references(&mut later);
        }

        let checking = self.checking;
        for (part, references) in parts.iter().zip(live_after.iter().rev()) {
            let need_binding = part.captures.needed_by(references);
            self.checking = checking && !need_binding;
            let child = self.node(part, state, true);
            self.checking = checking;
            let width = if checking && !need_binding {
                0
            } else {
                part.captures.len()
            };
            if width == 0 {
                bindings.push(quote!(#child?;));
            } else {
                let names = (0..width)
                    .map(|_| {
                        let name = self.local("value");
                        quote!(#name)
                    })
                    .collect::<Vec<_>>();
                let pattern = materialize(names.clone());
                let early = part
                    .captures
                    .bind_early(&names, references, checking, runtime);
                bindings.push(quote! {
                    let #pattern = #child?;
                    #early
                });
                if !checking {
                    slots.extend(names);
                }
            }
        }
        let output = materialize(slots);
        quote_spanned! {span=> (|| {
            #(#bindings)*
            Ok::<_, #runtime::Failure>(#output)
        })()}
    }

    fn construct(&mut self, construction: &Construction, state: &Ident, span: Span) -> TokenStream {
        let runtime = &self.context.crate_name;
        let checking = self.checking;
        let recognition_action = self.context.environment.recognition
            && construction.used_names.contains_name("recognition");
        if checking
            && construction.predicate.is_none()
            && !construction.fallible
            && !recognition_action
        {
            return self.node(&construction.body, state, true);
        }
        let source_span = self.local("action_start");
        let matched = self.local("matched");
        self.checking = false;
        let body = self.node(&construction.body, state, true);
        self.checking = checking;
        let action = &construction.action;
        let checkpoint = (construction.predicate.is_some() || construction.fallible)
            .then(|| quote!(let #source_span = #state.cursor();));
        let bind = construction.body.captures.bind_action(
            &matched,
            construction.uses_aggregate,
            &construction.used_names,
            runtime,
        );
        let verify = construction.predicate.as_ref().map(|predicate| {
            let predicate = self.context.with_effects(state, quote!((|| #predicate)()));
            quote! {
                if !(#predicate) {
                    return Err(#state.reject_predicate(#source_span));
                }
            }
        });
        let action = self.context.with_effects(state, quote!((|| #action)()));
        let build = if construction.fallible {
            let value = quote! {
                #action.map_err(|error| #runtime::Failure::semantic(#state.span_since(#source_span), error))
            };
            if self.checking {
                let output = self.rule_output;
                quote! { let _: #output = #value?; Ok::<(), #runtime::Failure>(()) }
            } else {
                value
            }
        } else if self.checking {
            if recognition_action {
                let output = self.rule_output;
                quote! { let _: #output = #action; Ok::<(), #runtime::Failure>(()) }
            } else {
                quote!(Ok::<(), #runtime::Failure>(()))
            }
        } else {
            quote!(Ok::<_, #runtime::Failure>(#action))
        };
        quote_spanned! {span=> (|| {
            #checkpoint
            let #matched = #body?;
            #bind
            #verify
            #build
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

        if self.checking {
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
