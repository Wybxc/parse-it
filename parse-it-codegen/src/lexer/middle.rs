use proc_macro2::TokenStream;

#[derive(Debug, Clone)]
pub struct Action {
    pub action: syn::Expr,
    pub fallible: bool,
    pub ret_ty: Option<syn::Type>,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub pattern: syn::LitStr,
    pub actions: (Action, Vec<Action>),
}

#[derive(Debug, Clone)]
pub struct LexerImpl {
    pub name: syn::Ident,
    pub rules: Vec<Rule>,
    pub vis: syn::Visibility,
    pub inputs: Vec<syn::PatType>,
    pub ret_ty: Option<syn::Type>,
}

#[derive(Debug, Clone)]
pub struct Middle {
    pub attrs: Vec<syn::Attribute>,
    pub crate_name: TokenStream,
    pub mod_name: syn::Ident,
    pub items: Vec<syn::Item>,
    pub lexers: Vec<LexerImpl>,
    pub lint_warnings: TokenStream,
    pub debug: bool,
    pub longest_match: bool,
    pub backend: crate::syntax::LexerBackend,
    pub replay_lexer: Option<bool>,
}
