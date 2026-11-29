use parse_it::{parse_it, ParseIt, SyntaxElement};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        mod first {
            pub Rule -> char { Hidden => self, }
            Hidden -> char { @'a' => self, }

            pub(super) mod list {
                pub Many<T; Item: T> -> Vec<T> { Item+ => self, }
            }
        }

        mod second {
            pub Rule -> char { Hidden => self, }
            Hidden -> char { @'b' => self, }

            pub Count(n: usize) -> usize { 'c'{n} => n, }
        }

        mod left {
            use super::right::Right;
            pub Left -> usize { value:Right 'a' => value + 1, 'x' => 1, }
        }
        mod right {
            use super::left::Left;
            pub Right -> usize { value:Left 'b' => value + 1, 'y' => 1, }
        }

        use first::{Rule as First, list::Many};
        use second::{Rule as Second, Count};
        use left::Left;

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

mod unaffected_by_extra_scopes {
    use parse_it::{parse_it, Failure, ParseInput, ParseIt};

    #[derive(Debug, PartialEq, Eq)]
    pub struct Word(char);

    struct Callback;
    impl Callback {
        fn read(input: &mut ParseInput<'_>) -> Result<Word, Failure> {
            input.parse_char('q').map(Word).map_err(Failure::from)
        }
    }

    mod public_constants {
        pub const COUNT: usize = 1;
    }

    macro_rules! scoped {
        ($name:ident { $($extra:tt)* }) => {
            parse_it! {
                #[parser]
                mod $name {
                    use super::{Callback, Word, Word as Value, public_constants};
                    pub use public_constants::*;
                    type Lexer = parse_it::CharLexer;
                    extern parser Other -> Value = Callback::read;
                    extern parser Relative -> Value = self::Callback::read;

                    $($extra)*
                    pub mod leaf {
                        use super::{Other, Relative, Value};
                        pub(in super::super) CallbackWord -> Value { Other '!' => self, Relative => self, }
                        pub Inferred { Other => self, }
                    }
                    pub Word -> Word { value:@'q'{COUNT} => Word(value[0]), }
                    #[cfg(any())]
                    pub mod disabled {
                        pub Missing -> MissingRustType { 'x' => (), }
                    }
                }
            }
        };
    }

    scoped!(plain {});
    scoped!(extended {
        mod unrelated {
            type Word = usize;
            pub Word -> Word { 'x' => 1, }
        }
    });

    #[test]
    fn a_new_scope_does_not_change_existing_names_or_apis() {
        let plain = plain::Word::default();
        let extended = extended::Word::default();
        for input in ["", "q", "qq", "x"] {
            assert_eq!(plain.parse_complete(input), extended.parse_complete(input));
            assert_eq!(plain.check(input), extended.check(input));
        }
        assert_eq!(plain.parse("q").unwrap(), Word('q'));
        assert_eq!(format!("{plain:?}"), "Word { _entry: () }");
        assert_eq!(format!("{extended:?}"), format!("{plain:?}"));
        assert_eq!(plain::COUNT, extended::COUNT);
        assert_eq!(plain::leaf::Inferred::default().parse("q"), Ok(Word('q')));
        assert_eq!(
            extended::leaf::CallbackWord::default().parse("q!"),
            Ok(Word('q'))
        );
        assert_eq!(
            plain::leaf::CallbackWord::default().parse("q"),
            Ok(Word('q'))
        );
        assert_eq!(
            extended::leaf::CallbackWord::default().parse("q"),
            Ok(Word('q'))
        );

        parse_it! {
            #[parser]
            #[cfg_attr(all(), cfg(any()))]
            mod inactive {
                type Lexer = MissingLexer;
                pub Invalid -> MissingRustType { empty => (), }
            }

            #[parser]
            mod in_function {
                type Lexer = parse_it::CharLexer;
                pub Local { @'x' => self, }
            }
        }
        assert_eq!(in_function::Local::default().parse("x"), Ok('x'));
    }
}

mod restricted_entry {
    struct Value;

    parse_it::parse_it! {
        #[parser]
        mod grammar {
            use super::Value;
            type Lexer = parse_it::CharLexer;
            pub(super) Restricted -> Value { 'x' => Value, }
        }
    }

    #[test]
    fn the_entry_does_not_publish_its_restricted_output() {
        use parse_it::ParseIt;
        let _: Value = grammar::Restricted::default().parse("x").unwrap();
    }
}

parse_it! {
    #[parser]
    mod argument_origins {
        type Lexer = parse_it::CharLexer;

        mod library {
            type Local = &'static str;
            fn length() -> usize { 9 }

            pub Decorate<Item> -> (Item::Output, Local, usize) {
                part:Item => (part, "library", length()),
            }
            pub Echo<Item> { Item => self, }
            pub AsTyped<T; Item: T> -> T { Item => self, }
            pub Wrapped<Item> { Item @'!' => self, }
        }

        pub mod first {
            type Local = char;
            fn length() -> usize { 2 }
            use super::library::{Decorate, Echo, AsTyped, Wrapped};

            pub Entry { Decorate<<Local>{length()}> => self, }
            pub Pure { Echo<@'q'> => self, }
            pub Explicit { AsTyped<Local; <Local>> => self, }
            pub Flat { Wrapped<(<Local> <Local>)> => self, }
        }

        pub mod second {
            type Local = char;
            fn length() -> usize { 3 }
            use super::library::Decorate;
            pub Entry { Decorate<<Local>{length()}> => self, }
        }
        #[cfg(any())]
        mod excluded {
            use super::library::{AsTyped, Decorate, Echo};
            type Local = MissingRustType;
            type Same = Local;
            pub Constraint { AsTyped<Same; <Local>> => self, }
            pub Root { Decorate<<Local>{unknown_length()}> => self, }
            pub Pure { Echo<@'q'> => self, }
            pub Cycle -> Local { empty prefix:Cycle 'a' => prefix, <Local> => self, }
        }
    }
}

#[test]
fn templates_keep_the_caller_scope_of_types_and_runtime_expressions() {
    let first = argument_origins::first::Entry::default();
    let second = argument_origins::second::Entry::default();
    assert_eq!(argument_origins::first::Pure::default().parse("q"), Ok('q'));
    assert_eq!(first.parse("ab"), Ok((vec!['a', 'b'], "library", 9)));
    assert_eq!(second.parse("abc"), Ok((vec!['a', 'b', 'c'], "library", 9)));
    assert!(first.check("abc").is_err());
    assert!(second.check("ab").is_err());
    assert_eq!(
        argument_origins::first::Explicit::default().parse("a"),
        Ok('a')
    );
    assert_eq!(
        argument_origins::first::Flat::default().parse("ab!"),
        Ok(('a', 'b', '!'))
    );
}
