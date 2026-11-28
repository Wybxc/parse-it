use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;

use crate::parser::middle::{Capture, Control, Middle, ParseOp, ParserImpl, Parsing, Value};

pub struct Context {
    crate_name: TokenStream,
    debug: bool,
    memo_type: syn::Ident,
    memos: syn::Ident,
}

impl Value {
    pub fn to_ident(self) -> syn::Ident {
        let val = self.id;
        format_ident!("r#__{}", val, span = Span::mixed_site())
    }
}

impl Capture {
    pub fn to_pat(&self) -> Result<TokenStream, TokenStream> {
        match self {
            Capture::Loud | Capture::Slient => Ok(quote! { _ }),
            Capture::Named(p, c) => match p.as_ref() {
                syn::Pat::Ident(_) => {
                    let c = c.to_pat()?;
                    Ok(quote! { #p @ #c })
                }
                _ => match c.as_ref() {
                    Capture::Loud | Capture::Slient => Ok(quote! { #p }),
                    _ => {
                        Err(quote_spanned! { p.span() => compile_error!("must be an ident here"); })
                    }
                },
            },
            Capture::Tuple(c1, c2) => {
                let c1 = c1.to_pat()?;
                let c2 = c2.to_pat()?;
                Ok(quote! { (#c1, #c2) })
            }
            Capture::TupleVec(c) => Ok(quote! { (#(#c),*) }),
        }
    }
}

impl Middle {
    pub fn expand(self) -> Result<TokenStream, TokenStream> {
        let mut result = TokenStream::new();
        let ctx = Context {
            crate_name: self.crate_name,
            debug: self.debug,
            memo_type: format_ident!("__ParseItMemos", span = Span::mixed_site()),
            memos: format_ident!("__parse_it_memos", span = Span::mixed_site()),
        };
        let memo_type = &ctx.memo_type;
        let crate_name = &ctx.crate_name;
        let fields = self
            .parsers
            .iter()
            .filter(|parser| parser.left_recursive)
            .map(|parser| {
                let field = memo_field(&parser.name);
                let ty = &parser.ret_ty;
                quote! { #field: #crate_name::memo::ParserMemo<#ty> }
            });
        result.extend(quote! {
            #[derive(Default)]
            struct #memo_type<'src> {
                source: ::std::marker::PhantomData<&'src str>,
                #(#fields,)*
            }
        });

        for parser in self.parsers {
            result.extend(parser.expand(&ctx)?);
        }

        let mod_name = self.mod_name;
        let attrs = self.attrs;
        let items = self.items;
        let lint_warnings = self.lint_warnings;
        Ok(quote! {
            #[allow(non_snake_case, unused_parens, clippy::double_parens, clippy::redundant_closure)]
            #(#attrs)*
            mod #mod_name {
                #(#items)*
                #lint_warnings
                #result
            }
        })
    }
}

#[derive(Default, Clone, Copy)]
pub struct StateToken(u32);

impl StateToken {
    pub fn new() -> Self {
        Self(0)
    }

    pub fn fork(self) -> Self {
        Self(self.0 + 1)
    }

    pub fn to_ident(self) -> syn::Ident {
        format_ident!("__state{}", self.0, span = Span::mixed_site())
    }
}

fn memo_field(name: &syn::Ident) -> syn::Ident {
    format_ident!("__memo_{}", name, span = Span::mixed_site())
}

impl ParserImpl {
    pub fn expand(self, ctx: &Context) -> Result<TokenStream, TokenStream> {
        let name = self.name;
        let vis = self.vis;
        let ret_ty = self.ret_ty;
        let crate_name = &ctx.crate_name;
        let memo_type = &ctx.memo_type;
        let memos = &ctx.memos;
        let state_token = StateToken::new();
        let state = state_token.to_ident();
        let parser = self.parser.expand(state_token, ctx, !self.left_recursive)?;
        let recovery_point = self.recovery.is_some();
        let recover = match self.recovery {
            Some(recovery) => {
                let until = recovery.until;
                let before = recovery.before;
                let fallback = recovery.fallback;
                let recovery_state = format_ident!("__recovery_state", span = Span::mixed_site());
                let error = format_ident!("__error", span = Span::mixed_site());
                quote! {
                    |#recovery_state, #error| {
                        #recovery_state.recover_until(#error, &[#(#until),*], &[#(#before),*])?;
                        Ok(#fallback)
                    }
                }
            }
            None => quote! { |_, error| Err(error) },
        };
        let parse = if self.left_recursive {
            let field = memo_field(&name);
            quote! { #memos.#field.parse(#state, #recovery_point, |#state| #parser, #recover) }
        } else {
            quote! { #state.rule(#recovery_point, |#state| #parser, #recover) }
        };
        let debug_print = if ctx.debug {
            let name = name.to_string();
            quote! {
                ::std::eprintln!("{} at byte {}: {}", #name, #state.offset(),
                    if result.is_ok() { "matched" } else { "failed" });
            }
        } else {
            quote! {}
        };

        Ok(quote! {
            #[derive(Debug, Default, Clone, Copy)]
            #vis struct #name { _entry: () }

            impl #name {
                fn parse_rule<'src>(
                    #state: &mut #crate_name::ParserState<'src, Lexer>,
                    #memos: &#memo_type<'src>,
                ) -> ::std::result::Result<#ret_ty, #crate_name::Failure> {
                    let result = #parse;
                    #debug_print
                    result
                }
            }

            impl #crate_name::ParseIt for #name {
                type Lexer = Lexer;
                type Output<'src> = #ret_ty;

                fn parse_stream<'src>(
                    &self,
                    state: &mut #crate_name::ParserState<'src, Lexer>
                ) -> ::std::result::Result<Self::Output<'src>, #crate_name::Error> {
                    let memos = #memo_type::default();
                    Self::parse_rule(state, &memos).map_err(#crate_name::Failure::into_error)
                }
            }
        })
    }
}

impl Parsing {
    fn expand(
        self,
        state_token: StateToken,
        ctx: &Context,
        strict_first: bool,
    ) -> Result<TokenStream, TokenStream> {
        let mut result = TokenStream::new();
        let span = self.span;
        let state = state_token.to_ident();
        let crate_name = &ctx.crate_name;
        let memos = &ctx.memos;
        let value = self.result();
        for (value, op) in self.into_iter() {
            let boundary = value.id;
            let value = value.to_ident();
            let op = match op {
                ParseOp::Control(control) => match control {
                    Control::Empty => quote_spanned! { span =>
                        let #value = Ok::<(), #crate_name::Failure>(());
                    },
                    Control::End => quote_spanned! { span => let #value = #state.end(); },
                    Control::Cut => quote_spanned! { span =>
                        #state.cut();
                        let #value = Ok::<(), #crate_name::Failure>(());
                    },
                },
                ParseOp::Just(c) => {
                    let result = match c {
                        syn::Lit::Str(lit_str) => {
                            quote_spanned! { span => #state.parse_str(#lit_str) }
                        }
                        syn::Lit::Char(lit_char) => {
                            quote_spanned! { span => #state.parse_char(#lit_char) }
                        }
                        _ => {
                            let e = "Unsupported literal";
                            return Err(quote_spanned! { c.span() => compile_error!(#e); });
                        }
                    };
                    quote_spanned! { span => let #value = #result.map_err(#crate_name::Failure::from); }
                }
                ParseOp::JustType(ty) => quote_spanned! { span =>
                    let #value = #state.parse_type::<#ty>().map_err(#crate_name::Failure::from);
                },
                ParseOp::Pat(p, caps) => quote_spanned! { span =>
                    let #value = #state.parse_pattern(::std::stringify!(#p), |tt| match *tt {
                        #p => Some((#(#caps),*)),
                        _ => None,
                    }).map_err(#crate_name::Failure::from);
                },
                ParseOp::Call(parser) => quote_spanned! { span =>
                    let #value = #parser::parse_rule(#state, #memos);
                },
                ParseOp::Map { parser, cap, expr } => {
                    let parser = parser.to_ident();
                    let capture = cap.to_pat()?;
                    quote_spanned! { span => let #value = #parser.map(|#capture| #expr); }
                }
                ParseOp::Then { prev, next } => {
                    let prev = prev.to_ident();
                    let next = next.expand(state_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = match #prev {
                            Ok(v1) => #next.map(|v2| (v1, v2)),
                            Err(e) => Err(e),
                        };
                    }
                }
                ParseOp::ThenIgnore { prev, next } => {
                    let prev = prev.to_ident();
                    let next = next.expand(state_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = match #prev {
                            Ok(v) => #next.map(|_| v),
                            Err(e) => Err(e),
                        };
                    }
                }
                ParseOp::IgnoreThen { prev, next } => {
                    let prev = prev.to_ident();
                    let next = next.expand(state_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = match #prev {
                            Ok(_) => #next,
                            Err(e) => Err(e),
                        };
                    }
                }
                ParseOp::Repeat { parser, at_least } => {
                    let fork_token = state_token.fork();
                    let fork = fork_token.to_ident();
                    let parser = parser.expand(fork_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = #state.repeat(#at_least, |#fork| #parser);
                    }
                }
                ParseOp::Optional { parser } => {
                    let fork_token = state_token.fork();
                    let fork = fork_token.to_ident();
                    let parser = parser.expand(fork_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = #state.optional(|#fork| #parser);
                    }
                }
                ParseOp::LookAhead { parser } => {
                    let fork_token = state_token.fork();
                    let fork = fork_token.to_ident();
                    let parser = parser.expand(fork_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = #state.look_ahead(|#fork| #parser);
                    }
                }
                ParseOp::LookAheadNot { parser } => {
                    let fork_token = state_token.fork();
                    let fork = fork_token.to_ident();
                    let parser = parser.expand(fork_token, ctx, true)?;
                    quote_spanned! { span =>
                        let #value = #state.look_ahead_not(|#fork| #parser);
                    }
                }
                ParseOp::Choice { parsers } => {
                    let fork_token = state_token.fork();
                    let fork = fork_token.to_ident();
                    let parsers = parsers
                        .into_iter()
                        .map(|p| p.expand(fork_token, ctx, true))
                        .collect::<Result<Vec<_>, _>>()?;
                    let count = parsers.len();
                    let indices = 0..count;
                    quote_spanned! { span =>
                        let #value = #state.choose(#boundary, #count, #strict_first, |#fork, index| {
                            match index {
                                #(#indices => #parsers,)*
                                _ => ::std::unreachable!(),
                            }
                        });
                    }
                }
            };
            result.extend(op);
        }
        let value = value.to_ident();
        Ok(quote_spanned! { span => {
            #result
            #value
        }})
    }
}
