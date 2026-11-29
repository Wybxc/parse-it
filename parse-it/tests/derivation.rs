use std::cell::Cell;

use parse_it::{parse_it, ParseIt};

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
