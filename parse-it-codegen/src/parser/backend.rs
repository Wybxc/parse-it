use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{visit_mut::VisitMut, Ident};

use super::{
    capture::{generated, materialize},
    core::{Bounds, Construction, Grammar, Kind, Node, Rule, RuleId, Terminal},
};

struct Context {
    crate_name: TokenStream,
    debug: bool,
    memo_type: Ident,
    memos: Ident,
    names: Vec<Ident>,
}

impl Grammar {
    pub fn expand(self) -> Result<TokenStream, TokenStream> {
        let context = Context {
            crate_name: self.crate_name,
            debug: self.debug,
            memo_type: generated("__ParseItMemos"),
            memos: generated("__parse_it_memos"),
            names: self.rules.iter().map(|rule| rule.name.clone()).collect(),
        };
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let fields = self
            .rules
            .iter()
            .filter(|rule| rule.left_recursive)
            .map(|rule| {
                let field = memo_field(rule.id);
                let output = &rule.output;
                quote! { #field: #runtime::memo::ParserMemo<#output> }
            });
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
                #[derive(Default)]
                struct #memo_type<'src> {
                    source: ::std::marker::PhantomData<&'src str>,
                    #(#fields,)*
                }
                #(#rules)*
            }
        })
    }
}

fn memo_field(id: RuleId) -> Ident {
    let id = id.0;
    format_ident!("__memo_{}", id, span = Span::mixed_site())
}

impl Rule {
    fn emit(&self, context: &Context) -> TokenStream {
        let runtime = &context.crate_name;
        let memo_type = &context.memo_type;
        let memos = &context.memos;
        let name = &self.name;
        let vis = &self.vis;
        let output = &self.output;
        let state = generated("__parse_it_state");

        let mut emitter = Emitter {
            context,
            next_ident: 0,
        };
        let parser = emitter.node(&self.body, &state, !self.left_recursive);
        let recovery_point = self.recovery.is_some();
        let recover = match &self.recovery {
            Some(recovery) => {
                let until = &recovery.until;
                let before = &recovery.before;
                let fallback = &recovery.fallback;
                let recovery_state = generated("__recovery_state");
                let error = generated("__recovery_error");
                quote! {
                    |#recovery_state, #error| {
                        #recovery_state.recover_until(#error, &[#(#until),*], &[#(#before),*])?;
                        Ok(#fallback)
                    }
                }
            }
            None => quote!(|_, error| Err(error)),
        };
        let parse = if self.left_recursive {
            let field = memo_field(self.id);
            quote! { #memos.#field.parse(#state, #recovery_point, |#state| #parser, #recover) }
        } else {
            quote! { #state.rule(#recovery_point, |#state| #parser, #recover) }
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
            #[derive(Debug, Default, Clone, Copy)]
            #vis struct #name { _entry: () }

            impl #name {
                fn parse_rule<'src>(
                    #state: &mut #runtime::ParserState<'src, Lexer>,
                    #memos: &#memo_type<'src>,
                ) -> ::std::result::Result<#output, #runtime::Failure> {
                    let result = #parse;
                    #trace
                    result
                }
            }

            impl #runtime::ParseIt for #name {
                type Lexer = Lexer;
                type Output<'src> = #output;

                fn parse_stream<'src>(
                    &self,
                    state: &mut #runtime::ParserState<'src, Lexer>
                ) -> ::std::result::Result<Self::Output<'src>, #runtime::Error> {
                    let memos = #memo_type::default();
                    Self::parse_rule(state, &memos).map_err(#runtime::Failure::into_error)
                }
            }
        }
    }
}

struct Emitter<'a> {
    context: &'a Context,
    next_ident: usize,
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
        let silent = node.captures.is_empty();
        match &node.kind {
            Kind::Empty => quote_spanned! {span=> Ok::<(), #runtime::Failure>(()) },
            Kind::End => quote_spanned! {span=> #state.end() },
            Kind::Cut => quote_spanned! {span=> { #state.cut(); Ok::<(), #runtime::Failure>(()) } },
            Kind::Terminal(terminal) => terminal.emit(state, runtime, span, silent),
            Kind::Call(rule) => {
                let name = &self.context.names[rule.0];
                let memos = &self.context.memos;
                let call = quote_spanned! {span=> #name::parse_rule(#state, #memos) };
                discard(call, silent)
            }
            Kind::Sequence(parts) => self.sequence(parts, state, span),
            Kind::Choice { id, branches } => {
                let fork = self.local("fork");
                let index = self.local("index");
                let count = branches.len();
                let indices = 0..count;
                let branches = branches
                    .iter()
                    .map(|branch| self.node(branch, &fork, true))
                    .collect::<Vec<_>>();
                quote_spanned! {span=>
                    #state.choose(#id, #count, #strict_first, |#fork, #index| match #index {
                        #(#indices => #branches,)*
                        _ => ::std::unreachable!(),
                    })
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
                    } => quote_spanned! {span=>
                        #state.#method(#min, Some(#max), |#fork| #body)
                    },
                    Bounds::Bounded { min, max: None } => {
                        let count = self.local("count");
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
            Kind::WithSpan { body, lexeme } => {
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
        for part in parts {
            let child = self.node(part, state, true);
            let width = part.captures.len();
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
                bindings.push(quote!(let #pattern = #child?;));
                slots.extend(names);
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
        let source_span = self.local("action_start");
        let matched = self.local("matched");
        let body = self.node(&construction.body, state, true);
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
            quote! {
                if !(|| #predicate)() {
                    return Err(#runtime::Failure::predicate(#state.span_since(#source_span)));
                }
            }
        });
        let build = if construction.fallible {
            quote! {
                (|| #action)().map_err(|error| #runtime::Failure::semantic(#state.span_since(#source_span), error))
            }
        } else {
            quote!(Ok::<_, #runtime::Failure>((|| #action)()))
        };
        quote_spanned! {span=> (|| {
            #checkpoint
            let #matched = #body?;
            #bind
            #verify
            #build
        })()}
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
                let fields = materialize(names.iter().map(|name| quote!(#name)).collect());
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
