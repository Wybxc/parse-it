use parse_it::{parse_it, ParseIt, SyntaxElement};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        grammar first {
            pub Rule -> char { Hidden => self, }
            Hidden -> char { @'a' => self, }

            grammar list {
                pub Many<T; Item: T> -> Vec<T> { Item+ => self, }
            }
        }

        grammar second {
            pub Rule -> char { Hidden => self, }
            Hidden -> char { @'b' => self, }

            pub Count(n: usize) -> usize { 'c'{n} => n, }
        }

        grammar left {
            import right::Right;
            pub Left -> usize { value:Right 'a' => value + 1, 'x' => 1, }
        }
        grammar right {
            import left::Left;
            pub Right -> usize { value:Left 'b' => value + 1, 'y' => 1, }
        }

        import first::{Rule as First, list::Many};
        import second::{Rule as Second, Count};
        import left::Left;

        pub Pair -> (char, char) { First Second => self, }
        pub List -> Vec<char> { Many<First> => self, }
        pub Repeated -> usize { Count(3) => self, }
        pub Recursive -> usize { Left => self, }
    }
}

#[test]
fn modules_resolve_private_helpers_templates_and_arguments_in_their_scope() {
    assert_eq!(grammar::Pair::default().parse("ab").unwrap(), ('a', 'b'));
    assert_eq!(
        grammar::List::default().parse("aaa").unwrap(),
        ['a', 'a', 'a']
    );
    assert_eq!(grammar::Repeated::default().parse("ccc").unwrap(), 3);
    let recursive = grammar::Recursive::default();
    assert_eq!(recursive.parse("xbaba").unwrap(), 5);
    recursive.check("yaba").unwrap();

    let tree = grammar::Pair::default().parse_syntax("ab");
    let SyntaxElement::Node(pair) = &tree.root().children()[0] else {
        panic!("expected the public rule");
    };
    let SyntaxElement::Node(first) = &pair.children()[0] else {
        panic!("expected the imported rule");
    };
    assert_eq!(first.kind(), "first::Rule");
}

#[derive(Debug, PartialEq, Eq)]
pub struct Expr(char);

parse_it! {
    #[parser]
    mod native {
        use super::Expr;
        type Lexer = parse_it::CharLexer;

        pub mod expression {
            use super::types::Type;
            use super::Expr;

            pub Expr -> Expr { value:Type => Expr(value), }
        }

        mod types {
            pub Type { @'a' => self, }
        }

        pub mod templates {
            pub Wrapped<Open, Item, Close> { ~Open Item ~Close => self, }
            pub NonEmpty<Item> -> Vec<Item::Output> { Item+ => self, }
        }

        use expression::Expr;
        use templates::{Wrapped, NonEmpty};
        use types::Type;

        pub Program -> Expr { Expr => self, }
        pub List { NonEmpty<Wrapped<'(', Type, ')'>> => self, }
    }

    #[parser]
    mod root_collision {
        use super::Expr;
        type Lexer = parse_it::CharLexer;

        pub Expr -> Expr { @'a' => Expr(self), }
    }
}

#[test]
fn native_modules_keep_grammar_and_rust_names_in_separate_namespaces() {
    assert_eq!(native::Program::default().parse("a").unwrap(), Expr('a'));
    assert_eq!(
        native::expression::Expr::default().parse("a").unwrap(),
        Expr('a')
    );
    assert_eq!(
        root_collision::Expr::default().parse("a").unwrap(),
        Expr('a')
    );
    assert_eq!(native::List::default().parse("(a)(a)").unwrap(), ['a', 'a']);
}

use parse_it as renamed_runtime;

parse_it! {
    #[parser]
    #[parse_it(crate = "super::renamed_runtime")]
    mod resolved {
        type Lexer = super::renamed_runtime::CharLexer;
        pub mod leaf {
            pub(super) Word { Spanned<@'b'> => self, }
        }
        use leaf::Word;
        pub Start { Word => self, }
    }
}

#[test]
fn native_output_inference_keeps_the_defining_runtime_path() {
    let parsed = resolved::Start::default().parse("b").unwrap();
    assert_eq!(parsed.value, 'b');
    assert_eq!(parsed.span, parse_it::Span { start: 0, end: 1 });
}

parse_it! {
    #[parser]
    #[path = "tests/fixtures/file-grammar/root.pit"]
    mod from_file;

    #[parser]
    mod files {
        type Lexer = parse_it::CharLexer;

        #[path = "tests/fixtures/file-grammar/mod.pit"]
        pub mod word;
        use word::Word;

        pub Pair { Word Word => self, }
    }
}

#[test]
fn grammar_file_modules_keep_nested_imports_and_public_entries() {
    assert_eq!(from_file::Word::default().parse("c").unwrap(), 'c');
    assert_eq!(files::word::Word::default().parse("x").unwrap(), 'x');
    assert_eq!(files::Pair::default().parse("xy").unwrap(), ('x', 'y'));
}
