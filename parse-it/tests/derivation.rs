use std::cell::Cell;

use parse_it::{parse_it, ParseIt, Span, Spanned};

thread_local! {
    static ACTIONS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, PartialEq, Eq)]
pub struct Owned(usize);

fn emit(value: usize) -> Owned {
    ACTIONS.with(|counter| counter.set(counter.get() + 1));
    Owned(value)
}

parse_it! {
    #[parser]
    #[parse_it(defer_actions = true)]
    mod grammar {
        use super::{emit, Owned};
        type Lexer = parse_it::CharLexer;

        pub A -> Owned {
            b:B 'a' => emit(b.0 + 1),
            'x' => emit(1),
        }
        B -> Owned {
            a:A 'b' => emit(a.0 + 1),
            'y' => emit(1),
        }

        pub Pair -> (Owned, Owned) { Empty Empty 'z' => self, }
        Empty -> Owned { empty => emit(0), }

        pub Filter -> Owned {
            n:A if n.0 >= 3 => n,
        }

        pub Dependent -> Vec<Owned> {
            size:Length ':' items:Items(size) '!' => items,
            size:Length ':' items:Items(size) '?' => items,
        }
        Length -> usize { '2' => 2, }
        Items(size: usize) -> Vec<Owned> { Piece{size} => self, }
        Piece -> Owned { 'a' => emit(1), }

        pub MacroArgument(value: &str) -> usize {
            'x' => {
                macro_rules! length { () => { value.len() }; }
                length!()
            },
        }
    }
}

#[test]
fn mutual_seed_growth_builds_move_only_values_once_per_selected_occurrence() {
    let parser = grammar::A::default();
    ACTIONS.with(|count| count.set(0));
    let source = "x".to_owned() + &"ba".repeat(320);
    parser.check(&source).unwrap();
    assert_eq!(ACTIONS.with(Cell::get), 0);
    assert_eq!(parser.parse(&source).unwrap(), Owned(641));
    assert_eq!(ACTIONS.with(Cell::get), 641);

    ACTIONS.with(|count| count.set(0));
    assert_eq!(
        grammar::Pair::default().parse("z").unwrap(),
        (Owned(0), Owned(0))
    );
    assert_eq!(ACTIONS.with(Cell::get), 2);
}

#[test]
fn recognition_dependencies_can_materialize_a_deferred_operand() {
    let parser = grammar::Filter::default();
    parser.check("xba").unwrap();
    assert!(parser.check("x").is_err());
    assert_eq!(parser.parse("xba").unwrap(), Owned(3));
    assert!(parser.parse_syntax("xba").is_complete());
}

#[test]
fn dependent_calls_only_build_selected_output() {
    let parser = grammar::Dependent::default();
    ACTIONS.with(|count| count.set(0));
    parser.check("2:aa?").unwrap();
    assert_eq!(ACTIONS.with(Cell::get), 0);
    assert_eq!(parser.parse("2:aa?").unwrap(), [Owned(1), Owned(1)]);
    assert_eq!(ACTIONS.with(Cell::get), 2);
    assert_eq!(
        grammar::MacroArgument::default()
            .parse("x", "hello")
            .unwrap(),
        5
    );
}

macro_rules! staged_variants {
    ($module:ident, $defer:literal) => {
        parse_it! {
            #[parser]
            #[parse_it(defer_actions = $defer)]
            mod $module {
                use super::{emit, Owned, Spanned};
                type Lexer = parse_it::CharLexer;

                pub Record -> (Vec<Spanned<Owned>>, Option<Owned>, (char, char)) {
                    size:Size ':' values:Values(size) ';' extra:Item?
                        Expect<'!'> suffix:[(@'x' @'y') | (@'y' @'x')]
                        if size < 3 => (values, extra, suffix),
                }
                Size -> usize { ch:<char> =>? ch.to_string().parse::<usize>(), }
                Values(size: usize) -> Vec<Spanned<Owned>> { Spanned<Item>{size} => self, }
                Item -> Owned { 'a' => emit(1), 'b' => emit(2), }
                pub Flat -> (char, char, Option<Owned>, &'src str) {
                    [(@'x' @'y') | (@'y' @'x')] Item? Lexeme<';'> => self,
                }
                pub List -> Vec<Owned> { SeparatedTrailing<Item, ','> => self, }
                pub Shadowed -> Owned { item:Item ~Use(item) item:Item => item, }
                Use(item: Owned) -> () { ':' if item.0 == 1 => (), }
            }
        }
    };
}

staged_variants!(eager, false);
staged_variants!(deferred, true);

#[test]
fn staged_sequences_preserve_captures_recognition_and_repair() {
    let eager = eager::Record::default();
    let deferred = deferred::Record::default();
    for source in [
        "2:ab;!xy",
        "1:b;a!yx",
        "0:;!xy",
        "1:b;xy",
        "3:aba;!xy",
        "x:a;!xy",
        "2:b;!xy",
        "2:ab;!xx",
    ] {
        let diagnostic = |error: parse_it::Error| error.diagnostic();
        assert_eq!(
            deferred.parse(source).map_err(diagnostic),
            eager.parse(source).map_err(diagnostic),
            "{source}"
        );
        assert_eq!(
            deferred.check(source).map_err(diagnostic),
            eager.check(source).map_err(diagnostic),
            "{source}"
        );
        let a = eager.parse_recovering(source);
        let b = deferred.parse_recovering(source);
        assert_eq!(a.output, b.output, "{source}");
        assert_eq!(
            a.errors.into_iter().map(diagnostic).collect::<Vec<_>>(),
            b.errors.into_iter().map(diagnostic).collect::<Vec<_>>(),
            "{source}"
        );
        let a = eager.parse_syntax(source);
        let b = deferred.parse_syntax(source);
        assert_eq!(a.root(), b.root(), "{source}");
        assert_eq!(a.diagnostics(), b.diagnostics(), "{source}");
    }

    let (values, _, _) = deferred.parse("2:ab;!xy").unwrap();
    assert_eq!(values[1].span, Span { start: 3, end: 4 });
    let flat = deferred::Flat::default().parse("yxa;").unwrap();
    assert_eq!(flat, ('y', 'x', Some(Owned(1)), ";"));
    assert_eq!(flat, eager::Flat::default().parse("yxa;").unwrap());
    assert_eq!(
        deferred::List::default().parse("a,b,").unwrap(),
        eager::List::default().parse("a,b,").unwrap()
    );
}

#[test]
fn deferred_output_and_owned_recognition_can_use_distinct_shadowing_bindings() {
    let eager = eager::Shadowed::default();
    let deferred = deferred::Shadowed::default();
    for input in ["a:b", "a:a", "b:a", "a:", "a:b!"] {
        assert_eq!(deferred.parse(input), eager.parse(input));
        assert_eq!(deferred.check(input), eager.check(input));
    }
    assert_eq!(deferred.parse("a:b"), Ok(Owned(2)));
}

parse_it! {
    #[parser]
    #[parse_it(defer_actions = "auto")]
    mod automatic {
        use super::{emit, Owned};
        type Lexer = parse_it::CharLexer;
        pub Seed -> Owned { empty prior:Seed '+' 'a' => emit(prior.0 + 1), 'a' => emit(1), }
        pub Simple -> Owned { Piece '!' => self, Piece '?' => self, }
        Piece -> Owned { 'a' => emit(1), }
        pub Loop -> Owned { prior:Loop '-' 'a' => emit(prior.0 + 1), 'a' => emit(1), }
    }
}

#[test]
fn automatic_deferral_selects_seed_growth_and_preserves_eager_and_loop_paths() {
    ACTIONS.with(|count| count.set(0));
    assert_eq!(automatic::Seed::default().parse("a+a+a"), Ok(Owned(3)));
    assert_eq!(ACTIONS.with(Cell::get), 3);
    ACTIONS.with(|count| count.set(0));
    assert_eq!(automatic::Simple::default().parse("a?"), Ok(Owned(1)));
    assert_eq!(ACTIONS.with(Cell::get), 2);
    ACTIONS.with(|count| count.set(0));
    assert_eq!(automatic::Loop::default().parse("a-a"), Ok(Owned(2)));
    assert_eq!(ACTIONS.with(Cell::get), 2);
}
