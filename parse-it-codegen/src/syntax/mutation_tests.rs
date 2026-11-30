use proc_macro2::{Group, TokenStream, TokenTree};
use quote::quote;

use super::{Mod, ParseIt};

fn expand(input: TokenStream) -> Result<(), TokenStream> {
    let parsed = syn::parse2::<ParseIt>(input).map_err(syn::Error::into_compile_error)?;
    for module in parsed.mods {
        match module {
            Mod::Parser(parser) => parser.compile()?.expand()?,
            Mod::Lexer(lexer) => lexer.compile()?.expand()?,
        };
    }
    Ok(())
}

struct Random(u64);

impl Random {
    fn index(&mut self, len: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) as usize % len
    }
}

fn mutate(input: TokenStream, fragments: &[TokenStream], random: &mut Random) -> TokenStream {
    let mut tokens: Vec<_> = input.into_iter().collect();
    if tokens.is_empty() {
        return fragments[random.index(fragments.len())].clone();
    }
    let at = random.index(tokens.len());
    match (&tokens[at], random.index(4)) {
        (TokenTree::Group(group), 0 | 1) => {
            let mut edit = Group::new(group.delimiter(), mutate(group.stream(), fragments, random));
            edit.set_span(group.span());
            tokens[at] = TokenTree::Group(edit);
        }
        (_, 1) => {
            tokens.remove(at);
        }
        (_, 2) => {
            tokens.insert(at, tokens[at].clone());
        }
        (_, choice) => {
            let end = at + usize::from(choice == 3);
            tokens.splice(at..end, fragments[random.index(fragments.len())].clone());
        }
    }
    tokens.into_iter().collect()
}

#[test]
fn token_mutations_report_invalid_grammars_without_panicking() {
    let seeds = [
        quote! {
            #[parser]
            mod grammar {
                type Lexer = parse_it::CharLexer;
                pub Start { Wrapped<Letter> => self, }
                Wrapped<Item> { '(' Item Expect<')'> => self, }
                Letter -> char { @'x' => self, }
            }
        },
        quote! {
            #[parser]
            mod grammar {
                type Lexer = parse_it::CharLexer;
                pub Start -> usize { Expr end => self, }
                Expr -> usize { lhs:Expr '+' ^ rhs:One => lhs + rhs, One => self, }
                One -> usize { &'1' '1' => 1, }
                Count(n: usize) -> () { 'a'{n} => (), }
            }
        },
        quote! {
            #[lexer]
            mod grammar {
                pub Tokens -> &'src str { r"[a-z]+" => self, r"\s+" => continue, }
            }
        },
    ];
    let fragments = [
        quote! { Missing },
        quote! { * },
        quote! { => },
        quote! { @ },
        quote! { ? },
        quote! { {3,1} },
        quote! { () },
        quote! { r"[" },
        quote! { r"a*" },
        quote! { empty },
    ];
    for (grammar, seed) in seeds.into_iter().enumerate() {
        assert!(
            expand(seed.clone()).is_ok(),
            "fuzz seed {grammar} must compile"
        );
        let mut random = Random(35417 + grammar as u64);
        let mut rejected = 0;
        for case in 0..512 {
            let input = mutate(seed.clone(), &fragments, &mut random);
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| expand(input.clone())))
                    .unwrap_or_else(|_| {
                        panic!("grammar seed {grammar}, case {case} panicked: {input}")
                    });
            if let Err(diagnostic) = outcome {
                assert!(
                    diagnostic.to_string().contains("compile_error"),
                    "grammar seed {grammar}, case {case} produced no error for {input}"
                );
                rejected += 1;
            }
        }
        assert!(
            rejected > 256,
            "grammar seed {grammar}: only {rejected} invalid mutations"
        );
    }
}
