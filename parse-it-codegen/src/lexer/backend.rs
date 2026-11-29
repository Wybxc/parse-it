use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{punctuated::Punctuated, visit_mut::VisitMut};

use crate::{
    lexer::middle::{Action, LexerImpl, Middle},
    syntax::LexerBackend,
    utils::capture_ident,
};

pub struct Context {
    crate_name: TokenStream,
    lexbuf: syn::Ident,
    debug: bool,
    longest_match: bool,
    backend: LexerBackend,
    replay_lexer: Option<bool>,
}

impl Middle {
    pub fn expand(self) -> Result<TokenStream, TokenStream> {
        let mut result = TokenStream::new();
        let ctx = Context {
            crate_name: self.crate_name,
            lexbuf: format_ident!("__lexbuf", span = Span::mixed_site()),
            debug: self.debug,
            longest_match: self.longest_match,
            backend: self.backend,
            replay_lexer: self.replay_lexer,
        };

        for lexer in self.lexers {
            result.extend(lexer.expand(&ctx)?);
        }

        let mod_name = self.mod_name;
        let attrs = self.attrs;
        let items = self.items;
        let warnings = self.lint_warnings;
        Ok(quote! {
            #[allow(non_snake_case)]
            #(#attrs)*
            mod #mod_name {
                #(#items)*
                #warnings
                #result
            }
        })
    }
}

impl LexerImpl {
    pub fn expand(self, ctx: &Context) -> Result<TokenStream, TokenStream> {
        let replay_lexer = !ctx.debug
            && ctx.replay_lexer.unwrap_or_else(|| {
                self.rules.iter().all(|rule| {
                    rule.actions.0.replayable() && rule.actions.1.iter().all(Action::replayable)
                })
            });
        let name = self.name;
        let vis = self.vis;
        let inputs = self.inputs;
        let ret_ty = if let Some(ref ret_ty) = self.ret_ty {
            quote! { #ret_ty }
        } else {
            quote! { () }
        };

        let capture = capture_ident();
        let mut regexes = vec![];
        let mut actions = vec![];
        for (i, rule) in self.rules.into_iter().enumerate() {
            regexes.push(rule.pattern);
            let (action, _) = rule.actions.1.into_iter().try_fold(
                rule.actions.0.expand(ctx)?,
                |(inner, inner_ty), it| -> Result<_, TokenStream> {
                    let (action, ret_ty) = it.expand(ctx)?;
                    Ok((
                        quote! {{
                            let #capture: #inner_ty = #inner;
                            #action
                        }},
                        ret_ty,
                    ))
                },
            )?;
            actions.push(quote! {
                #i => #action
            });
        }

        let crate_name = &ctx.crate_name;
        let matcher = matcher(ctx, &regexes);
        let lexbuf = &ctx.lexbuf;
        let state_type = quote! { #crate_name::LexerState<'src> };
        // A lex! sublexer must still fail if it runs out of input inside a token.
        let allow_eof = format_ident!("__allow_eof", span = Span::mixed_site());
        let token_start = format_ident!("__token_start", span = Span::mixed_site());
        let previous_offset = format_ident!("__previous_offset", span = Span::mixed_site());
        let offset = format_ident!("__offset", span = Span::mixed_site());
        let (run_signature, eof_check, wrappers) = if inputs.is_empty() {
            (
                quote! {
                    fn __parse_it_run<'src>(#lexbuf: &mut #state_type, #allow_eof: bool)
                },
                quote! {
                    if #allow_eof && #lexbuf.is_empty() {
                        return Ok(None);
                    }
                },
                quote! {
                    impl #name {
                        pub fn run<'src>(#lexbuf: &mut #state_type) -> Result<Option<#ret_ty>, #crate_name::LexError> {
                            Self::__parse_it_run(#lexbuf, false)
                        }
                    }

                    impl #crate_name::LexIt for #name {
                        type Token<'src> = #ret_ty;
                        const REPLAYABLE: bool = #replay_lexer;

                        fn new() -> Self {
                            Self
                        }

                        fn try_next<'src>(
                            &mut self,
                            #lexbuf: &mut #state_type,
                        ) -> Result<Option<Self::Token<'src>>, #crate_name::LexError> {
                            Self::__parse_it_run(#lexbuf, true)
                        }
                    }
                },
            )
        } else {
            (
                quote! {
                    pub fn run<'src>(#lexbuf: &mut #crate_name::lexer::LexerState<'src>, #(#inputs),*)
                },
                quote! {},
                quote! {},
            )
        };

        let debug = if ctx.debug {
            quote! { ::std::eprintln!("{} lexed {:?} at {:?}", ::std::stringify!(#name), pat, #lexbuf.span()); }
        } else {
            quote! {}
        };
        Ok(quote! {
            #[derive(Clone, Copy, Debug)]
            #vis struct #name;

            impl #name {
                thread_local! {
                    static MATCHER: #crate_name::lexer::RuleMatcher = #matcher.expect("valid lexer rules");
                }

                #[allow(
                    dead_code,
                    unreachable_code,
                    clippy::never_loop,
                    clippy::let_unit_value,
                    clippy::unit_arg,
                    clippy::useless_conversion,
                    clippy::diverging_sub_expression
                )]
                #run_signature -> Result<Option<#ret_ty>, #crate_name::LexError> {
                    Self::MATCHER.with(|matcher| {
                        let mut #previous_offset = None;
                        'lex: loop {
                            let #offset = #lexbuf.cursor().offset();
                            if #previous_offset == Some(#offset) {
                                return Err(#crate_name::LexError::new(
                                    #crate_name::LexErrorKind::NoProgress, #crate_name::Span::empty(#offset),
                                ));
                            }
                            #previous_offset = Some(#offset);
                            if let Some(pat) = #lexbuf.run_rules(matcher) {
                                let #token_start = #lexbuf.span().start;
                                let #capture = #lexbuf.lexeme();
                                let value = match pat.as_u32() as usize {
                                    #(#actions,)*
                                    _ => unreachable!(),
                                };
                                #lexbuf.finish_token(#token_start);
                                #debug
                                return Ok(Some(value));
                            } else {
                                #eof_check
                                return Err(#lexbuf.error());
                            }
                        }
                        Ok(None)
                    })
                }
            }

            #wrappers
        })
    }
}

fn matcher(context: &Context, patterns: &[syn::LitStr]) -> TokenStream {
    let runtime = &context.crate_name;
    let matcher = quote!(#runtime::lexer::RuleMatcher);
    let longest = context.longest_match;
    if longest {
        match context.backend {
            LexerBackend::Auto => {}
            LexerBackend::Nfa => return quote!(#matcher::nfa(&[#(#patterns),*])),
            LexerBackend::Embedded => {
                if let Some((little, big)) = embedded_dfa(patterns) {
                    let little_len = little.value().len();
                    let big_len = big.value().len();
                    let aligned = quote!(#runtime::lexer::AlignedDfa);
                    return quote!({
                        #[cfg(target_endian = "little")]
                        static IMAGE: #aligned<#little_len> = #aligned(*#little);
                        #[cfg(target_endian = "big")]
                        static IMAGE: #aligned<#big_len> = #aligned(*#big);
                        #matcher::from_embedded(&[#(#patterns),*], &IMAGE.0)
                    });
                }
                return quote!(#matcher::nfa(&[#(#patterns),*]));
            }
        }
    }
    quote!(#matcher::new(&[#(#patterns),*], #longest))
}

fn embedded_dfa(patterns: &[syn::LitStr]) -> Option<(syn::LitByteStr, syn::LitByteStr)> {
    use regex_automata::{
        dfa::{dense, StartKind},
        MatchKind,
    };

    const SIZE: usize = 64 * 1024;
    let patterns = patterns.iter().map(syn::LitStr::value).collect::<Vec<_>>();
    let config = dense::Config::new()
        .start_kind(StartKind::Anchored)
        .match_kind(MatchKind::All)
        .dfa_size_limit(Some(SIZE))
        .determinize_size_limit(Some(4 * 1024 * 1024));
    let dfa = dense::Builder::new()
        .configure(config)
        .build_many(&patterns)
        .ok()?;
    let (little, little_pad) = dfa.to_bytes_little_endian();
    let (big, big_pad) = dfa.to_bytes_big_endian();
    if little.len() - little_pad > SIZE || big.len() - big_pad > SIZE {
        return None;
    }
    Some((
        syn::LitByteStr::new(&little[little_pad..], Span::call_site()),
        syn::LitByteStr::new(&big[big_pad..], Span::call_site()),
    ))
}

struct ExpandLexMacroVisitor {
    crate_name: TokenStream,
    lexbuf: syn::Ident,
    failure: Vec<TokenStream>,
}

impl ExpandLexMacroVisitor {
    pub fn new(crate_name: TokenStream, lexbuf: syn::Ident) -> Self {
        Self {
            crate_name,
            lexbuf,
            failure: vec![],
        }
    }

    pub fn failure(self) -> Option<TokenStream> {
        self.failure.into_iter().reduce(|mut a, b| {
            a.extend(b);
            a
        })
    }
}

impl VisitMut for ExpandLexMacroVisitor {
    fn visit_macro_mut(&mut self, i: &mut syn::Macro) {
        let required = i.path.is_ident("lex_one");
        if required || i.path.is_ident("lex") {
            struct LexMacro {
                pub lexer: syn::Ident,
                pub args: Vec<syn::Expr>,
            }
            impl syn::parse::Parse for LexMacro {
                fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
                    let lexer = input.parse()?;
                    let args = if input.peek(syn::token::Paren) {
                        let content;
                        syn::parenthesized!(content in input);

                        let args =
                            Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated(&content)?;
                        args.into_iter().collect()
                    } else {
                        vec![]
                    };
                    Ok(Self { lexer, args })
                }
            }

            let crate_name = &self.crate_name;
            let lexbuf = &self.lexbuf;
            match syn::parse2::<LexMacro>(i.tokens.clone()) {
                Ok(lex_macro) => {
                    let LexMacro { lexer, args } = lex_macro;
                    i.path = syn::parse_quote!(#crate_name::identity);
                    let input = format_ident!("__sublexer_input", span = Span::mixed_site());
                    let call = quote!(#lexbuf.sublexer(|#input| #lexer::run(#input, #(#args),*))?);
                    i.tokens = if required {
                        quote! { (#call).ok_or_else(|| #lexbuf.error())? }
                    } else {
                        call
                    };
                }
                Err(e) => self.failure.push(e.to_compile_error()),
            }
        }
    }
}

impl Action {
    fn replayable(&self) -> bool {
        fn repeatable(expression: &syn::Expr) -> bool {
            match expression {
                syn::Expr::Lit(_) => true,
                syn::Expr::Path(path) => path.path.is_ident(&capture_ident()),
                syn::Expr::Tuple(tuple) => tuple.elems.iter().all(repeatable),
                syn::Expr::Group(group) => repeatable(&group.expr),
                syn::Expr::Paren(paren) => repeatable(&paren.expr),
                syn::Expr::Continue(value) => value.label.is_none(),
                syn::Expr::Break(value) => value.label.is_none() && value.expr.is_none(),
                _ => false,
            }
        }

        !self.fallible && repeatable(&self.action)
    }

    pub fn expand(&self, ctx: &Context) -> Result<(TokenStream, TokenStream), TokenStream> {
        let mut action = self.action.clone();

        let mut visitor = ExpandLexMacroVisitor::new(ctx.crate_name.clone(), ctx.lexbuf.clone());
        visitor.visit_expr_mut(&mut action);
        if let Some(failure) = visitor.failure() {
            return Err(failure);
        }

        let ret_ty = self.ret_ty();
        if self.fallible {
            let crate_name = &ctx.crate_name;
            let lexbuf = &ctx.lexbuf;
            return Ok((
                quote! {{
                    (#action).map_err(|error| {
                        #crate_name::LexError::new(#crate_name::LexErrorKind::InvalidLiteral, #lexbuf.span())
                            .with_message(::std::string::ToString::to_string(&error))
                    })?
                }},
                ret_ty,
            ));
        }
        Ok((
            quote! {
                #action
            },
            ret_ty,
        ))
    }

    pub fn ret_ty(&self) -> TokenStream {
        if let Some(ref ret_ty) = self.ret_ty {
            quote! { #ret_ty }
        } else {
            quote! { () }
        }
    }
}
