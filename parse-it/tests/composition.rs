use parse_it::{parse_it, Failure, ParseInput, ParseIt};

fn pair(input: &mut ParseInput<'_>) -> Result<char, Failure> {
    input.parse_char('(')?;
    let ch = input.parse_char('a')?;
    input.parse_char(')')?;
    Ok(ch)
}

fn no_progress(_input: &mut ParseInput<'_>) -> Result<(), Failure> {
    Ok(())
}

parse_it! {
    #[parser]
    mod lists {
        type Lexer = parse_it::CharLexer;

        pub DelimitedList -> Vec<char> { Delimited<'[', Separated<Item, ','>, ']'> => self, }
        pub TrailingList -> Vec<char> { SeparatedTrailing<Item, ','> => self, }
        pub RequiredList -> Vec<char> { Separated1<Item, ','> => self, }
        pub UntilMarker -> Vec<char> { ManyUntil<Item, '!'> => self, }
        pub Ended -> char { Terminated<Item, '!'> => self, }
        pub UntilRepair { ManyUntil<Item, Expect<'!'>> => self, }
        pub ExpandedUntilRepair { (!Expect<'!'> Item)* Expect<'!'> => self, }
        Item -> char { @['a' | 'b'] => self, }
    }

    #[parser]
    mod counted {
        type Lexer = parse_it::CharLexer;

        pub Array -> Vec<char> {
            n:Length ':' items:Elements(n) => items,
        }

        pub EmptyItems(size: usize) -> () { empty{size} => (), }

        pub Elements(size: usize) -> Vec<char> {
            @'a'{size} => self,
        }

        Length -> usize {
            @<char> if self.is_ascii_digit() => self.to_digit(10).unwrap() as usize,
        }
    }

    #[parser]
    mod templates {
        type Lexer = parse_it::CharLexer;

        pub Letters -> Vec<char> { SeparatedCustom<Letter, ','> => self, }
        pub Explicit -> Vec<char> { SeparatedCustom<char; @'x', ';'> => self, }
        pub Nested -> Vec<Vec<char>> { SeparatedCustom<Letters, ';'> => self, }
        pub RightRecursive -> Vec<char> { Tail<Letter> => self, }

        SeparatedCustom<T; Item: T, Sep: _> -> Vec<T> {
            head:Item tail:(~Sep Item)* => {
                let mut result: Vec<T> = vec![head];
                result.extend(tail);
                result
            },
        }

        Tail<T; Item: T> -> Vec<T> {
            head:Item tail:Tail<Item> => {
                let mut result = vec![head];
                result.extend(tail);
                result
            },
            empty => Vec::new(),
        }

        pub Projected -> Vec<(char, char)> {
            ProjectedList<[@('a' 'b') | @('c' 'd')], ','> => self,
        }

        ProjectedList<Item, Sep> -> Vec<Item::Output> {
            Separated<Item, Sep> => self,
        }

        Letter -> char { @['a' | 'b'] => self, }
    }

    #[parser]
    mod external {
        type Lexer = parse_it::CharLexer;

        extern parser Pair -> char = super::pair;
        extern parser MaybeEmpty = super::no_progress;
        #[consumes_input]
        extern parser Lying = super::no_progress;

        pub Wrapped -> char {
            Pair => self,
            '(' @'x' ')' => self,
        }

        pub Bad -> () { Lying => self, }
        pub Stuck -> () { ~MaybeEmpty* => (), }
    }
}

#[test]
fn library_combinators_distinguish_bounds_and_trailing_separators() {
    let list = lists::DelimitedList::default();
    assert!(list.parse("[]").unwrap().is_empty());
    assert_eq!(list.parse("[a,b]").unwrap(), vec!['a', 'b']);
    assert!(list.parse("[a,]").is_err());
    assert_eq!(
        lists::TrailingList::default().parse("a,b,").unwrap(),
        vec!['a', 'b']
    );
    assert!(lists::TrailingList::default().parse("a,,").is_err());
    assert!(lists::RequiredList::default().parse("").is_err());
    assert_eq!(
        lists::UntilMarker::default().parse("ab!").unwrap(),
        vec!['a', 'b']
    );
    assert_eq!(lists::Ended::default().parse("a!").unwrap(), 'a');
}

#[test]
fn handwritten_rules_use_the_same_checkpoint_and_failure_semantics() {
    let parser = external::Wrapped::default();
    assert_eq!(parser.parse("(a)").unwrap(), 'a');
    assert_eq!(parser.parse("(x)").unwrap(), 'x');
    assert!(parser.check("(x)").is_ok());
    assert!(external::Bad::default()
        .parse("")
        .unwrap_err()
        .to_string()
        .contains("consumes_input"));
}

#[test]
fn value_parameters_can_read_earlier_named_captures_in_emit_and_check_modes() {
    let parser = counted::Array::default();
    assert_eq!(parser.parse("3:aaa").unwrap(), vec!['a'; 3]);
    assert!(parser.parse("0:").unwrap().is_empty());
    assert!(parser.parse("3:aa").is_err());
    assert!(parser.check("3:aaa").is_ok());
    assert!(parser.check("3:aa").is_err());
    assert_eq!(
        counted::Elements::default().parse("aa", 2).unwrap(),
        vec!['a'; 2]
    );
    assert!(counted::Elements::default().check("aaa", 2).is_err());
}

#[test]
fn templates_are_instantiated_with_inferred_or_explicit_types() {
    assert_eq!(
        templates::Letters::default().parse("a,b").unwrap(),
        vec!['a', 'b']
    );
    assert_eq!(
        templates::Explicit::default().parse("x;x").unwrap(),
        vec!['x', 'x']
    );
    assert_eq!(
        templates::Nested::default().parse("a,b;b").unwrap(),
        vec![vec!['a', 'b'], vec!['b']]
    );
    assert_eq!(
        templates::RightRecursive::default().parse("abb").unwrap(),
        vec!['a', 'b', 'b']
    );
    assert!(templates::RightRecursive::default().check("abb").is_ok());
}

#[test]
fn empty_dynamic_repetition_is_bounded_and_unknown_progress_is_checked() {
    let parser = counted::EmptyItems::default();
    parser.parse("", 2).unwrap();
    assert_eq!(
        parser.parse("", usize::MAX).unwrap_err().kind(),
        parse_it::ErrorKind::ResourceLimit
    );
    assert_eq!(
        parser.check("", usize::MAX).unwrap_err().kind(),
        parse_it::ErrorKind::ResourceLimit
    );
    assert_eq!(
        external::Stuck::default().parse("").unwrap_err().kind(),
        parse_it::ErrorKind::NoProgress
    );
}

#[derive(Debug, PartialEq, Eq)]
pub struct Parcel(char);

parse_it! {
    #[parser]
    mod owned_arguments {
        use super::Parcel;
        type Lexer = parse_it::CharLexer;

        pub Moving -> Parcel {
            ticket:Ticket ':' result:Consume(ticket) => result,
        }

        pub Discarded -> () {
            ~[((ticket:Ticket) ':' Consume(ticket)) | 'b'] => (),
        }

        pub Borrowing -> Parcel {
            ticket:Ticket ':' ~Inspect(&ticket) => self,
        }

        pub LocalBinding -> (Parcel, Parcel) {
            WithNamed<(ticket:Ticket ~Inspect(&ticket))> => self,
        }
        WithNamed<Arg> -> (Parcel, Parcel) {
            ref ticket:Ticket Arg => self,
        }

        pub Cloning -> (String, String) {
            text:Text ':' other:ConsumeText(text.clone()) => (text, other),
        }

        Ticket -> Parcel { data:@'a' => Parcel(data), }
        Text -> String { 'a' => "a".to_owned(), }

        Consume(ticket: Parcel) -> Parcel {
            value:<char> if value == ticket.0 => ticket,
        }
        Inspect(ticket: &Parcel) -> () {
            value:<char> if value == ticket.0 => (),
        }
        ConsumeText(text: String) -> String {
            value:<char> if text.starts_with(value) => text,
        }
    }
}

#[test]
fn dependent_arguments_move_borrow_and_explicitly_clone_values() {
    let moved = owned_arguments::Moving::default();
    let borrowed = owned_arguments::Borrowing::default();
    let cloned = owned_arguments::Cloning::default();
    assert_eq!(moved.parse("a:a").unwrap(), Parcel('a'));
    assert_eq!(borrowed.parse("a:a").unwrap(), Parcel('a'));
    assert_eq!(
        cloned.parse("a:a").unwrap(),
        (String::from("a"), String::from("a"))
    );
    let local = owned_arguments::LocalBinding::default();
    assert_eq!(local.parse("aaa"), Ok((Parcel('a'), Parcel('a'))));
    assert!(local.check("aab").is_err());
    for input in ["a:a", "a:b", "a:", "a:a!"] {
        assert_eq!(moved.check(input).is_ok(), moved.parse(input).is_ok());
        assert_eq!(borrowed.check(input).is_ok(), borrowed.parse(input).is_ok());
        assert_eq!(cloned.check(input).is_ok(), cloned.parse(input).is_ok());
    }
}

thread_local! {
    static LIVE_VALUES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug)]
pub struct TrackedParcel(char);

impl TrackedParcel {
    fn new(key: char) -> Self {
        LIVE_VALUES.with(|live| live.set(live.get() + 1));
        Self(key)
    }
}

impl Drop for TrackedParcel {
    fn drop(&mut self) {
        LIVE_VALUES.with(|live| live.set(live.get().checked_sub(1).unwrap()));
    }
}

parse_it! {
    #[parser]
    mod owned_alternatives {
        use super::TrackedParcel;
        type Lexer = parse_it::CharLexer;

        pub Select -> TrackedParcel {
            data:Make ~Inspect(&data) '!' => data,
            data:Make accepted:Pass(data) '?' => accepted,
        }

        Make -> TrackedParcel { value:@'a' => TrackedParcel::new(value), }

        Inspect(parcel: &TrackedParcel) -> () { 'a' if parcel.0 == 'a' => (), }

        Pass(parcel: TrackedParcel) -> TrackedParcel { 'a' if parcel.0 == 'a' => parcel, }
    }
}

#[test]
fn abandoned_and_accepted_branches_drop_owned_captures_exactly_once() {
    let parser = owned_alternatives::Select::default();
    parser.check("aa?").unwrap();
    assert_eq!(LIVE_VALUES.with(std::cell::Cell::get), 0);

    let output = parser.parse("aa?").unwrap();
    assert_eq!(output.0, 'a');
    assert_eq!(LIVE_VALUES.with(std::cell::Cell::get), 1);
    drop(output);
    assert_eq!(LIVE_VALUES.with(std::cell::Cell::get), 0);

    assert!(parser.parse("aa*").is_err());
    assert_eq!(LIVE_VALUES.with(std::cell::Cell::get), 0);
}

#[test]
fn template_projection_infers_the_capture_tuple_of_a_composed_argument() {
    let parser = templates::Projected::default();
    assert_eq!(
        parser.parse("ab,cd,ab").unwrap(),
        [('a', 'b'), ('c', 'd'), ('a', 'b')]
    );
    assert!(parser.check("cd,ab").is_ok());
    assert!(parser.check("ab,c").is_err());
}

parse_it! {
    #[parser]
    mod capture_projection {
        type Lexer = parse_it::CharLexer;

        pub Bare { 'x' => self, }
        pub Untyped { Forward<'x'> => self, }
        pub TypedCharacter { Echo<@'x'> => self, }
        pub TypedSilent { Echo<'x'> => self, }
        pub TypedText { Echo<@"x"> => self, }
        pub ExplicitlySilent { Echo<~'x'> => self, }
        pub TypedWrapped { Echo<Spanned<(@'x' @'y')?>> => self, }
        pub PreserveSpan { Spanned<'x'> => self, }

        Forward<Item> { Item => self, }
        Echo<Item> -> Item::Output { Item => self, }
    }
}

#[test]
fn literal_captures_follow_the_expression_in_all_template_arguments() {
    assert_eq!(capture_projection::Bare::default().parse("x"), Ok(()));
    assert_eq!(capture_projection::Untyped::default().parse("x"), Ok(()));
    assert_eq!(
        capture_projection::TypedSilent::default().parse("x"),
        Ok(())
    );
    assert_eq!(
        capture_projection::TypedCharacter::default().parse("x"),
        Ok('x')
    );
    assert_eq!(capture_projection::TypedText::default().parse("x"), Ok("x"));
    assert_eq!(
        capture_projection::ExplicitlySilent::default().parse("x"),
        Ok(())
    );
    let wrapped = capture_projection::TypedWrapped::default();
    assert_eq!(wrapped.parse("xy").unwrap().value, Some(('x', 'y')));
    assert_eq!(wrapped.parse("").unwrap().value, None);
    let _: () = capture_projection::PreserveSpan::default()
        .parse("x")
        .unwrap()
        .value;
}

#[test]
fn erased_values_still_supply_local_recognition_dependencies() {
    let parser = owned_arguments::Discarded::default();
    for input in ["a:a", "b"] {
        assert!(parser.parse(input).is_ok());
        assert!(parser.check(input).is_ok());
        let tree = parser.parse_syntax(input);
        assert!(tree.is_complete());
        assert_eq!(tree.dependency().consumed.end.get(), input.len());
    }
    for input in ["a:b", "a:"] {
        assert!(parser.parse(input).is_err());
        assert!(parser.check(input).is_err());
    }
}

#[test]
fn many_until_desugars_to_a_probe_loop_and_a_final_match() {
    let library = lists::UntilRepair::default();
    let expanded = lists::ExpandedUntilRepair::default();
    for input in ["!", "ab!", "ab", "!a", "ax!"] {
        assert_eq!(library.parse(input), expanded.parse(input));
        assert_eq!(library.check(input), expanded.check(input));
        let library = library.parse_recovering(input);
        let expanded = expanded.parse_recovering(input);
        assert_eq!(library.output, expanded.output);
        assert_eq!(library.errors, expanded.errors);
    }
}

parse_it! {
    #[parser]
    mod arguments_are_expressions {
        type Lexer = parse_it::CharLexer;

        pub struct Output<T>(pub T);
        pub struct Item;
        LegitimateRustType<Item> -> Output<Item> { ~Item => Output(Item), }
        pub Legal { LegitimateRustType<'x'> => self, }

        Untyped<Item> { Item @'z' => self, }
        Typed<Item> -> (char, char, char) { Item @'z' => self, }
        Forced<T; Item: T> -> (char, char, char) { Item @'z' => self, }
        pub Flat { Untyped<(@'x' @'y')> => self, }
        pub FlatTyped { Typed<(@'x' @'y')> => self, }
        pub FlatAnnotated { Forced<(char, char); (@'x' @'y')> => self, }

        UntypedChoice<Term> -> char { Term 'b' => '1', 'a' => '2', }
        TypedChoice<T; Term: T> -> char { Term 'b' => '1', 'a' => '2', }
        pub Choice { UntypedChoice<('a' ^ @'c')> => self, }
        pub ChoiceAnnotated { TypedChoice<char; ('a' ^ @'c')> => self, }
    }
}

#[test]
fn type_constraints_add_no_capture_cut_or_rule_depth_boundaries() {
    use arguments_are_expressions as grammar;
    let _typed_value: grammar::Output<grammar::Item> =
        grammar::Legal::default().parse("x").unwrap();
    let limits = parse_it::ResourceLimits {
        max_rule_depth: 2,
        ..Default::default()
    };
    let expected = Ok(('x', 'y', 'z'));
    assert_eq!(
        grammar::Flat::default().with_limits(limits).parse("xyz"),
        expected
    );
    assert_eq!(
        grammar::FlatTyped::default()
            .with_limits(limits)
            .parse("xyz"),
        expected
    );
    assert_eq!(
        grammar::FlatAnnotated::default()
            .with_limits(limits)
            .parse("xyz"),
        expected
    );
    let plain = grammar::Choice::default();
    let annotated = grammar::ChoiceAnnotated::default();
    for source in ["", "a", "ab", "ac", "acb", "acbb"] {
        assert_eq!(plain.parse(source), annotated.parse(source), "{source}");
        assert_eq!(plain.check(source), annotated.check(source), "{source}");
        assert_eq!(
            plain.parse_syntax(source).dependency(),
            annotated.parse_syntax(source).dependency()
        );
    }
    assert!(annotated.parse("a").is_err());
}

parse_it! {
    #[parser]
    mod list_progress {
        type Lexer = parse_it::CharLexer;
        pub Primitive -> () { ~Separated1<&'a', ','> => (), }
        pub Template -> () { Unchecked<&'a', ','> => (), }
        Unchecked<Item, Separator> -> () { ~Item (~Separator ~Item)* => (), }
    }
}

#[test]
fn a_repetition_template_cannot_enforce_first_item_progress() {
    assert_eq!(
        list_progress::Template::default()
            .parse_prefix("a")
            .unwrap()
            .consumed
            .end,
        0
    );
    assert_eq!(
        list_progress::Primitive::default()
            .parse_prefix("a")
            .unwrap_err()
            .kind(),
        parse_it::ErrorKind::NoProgress
    );
}
