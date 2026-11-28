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
        pub Explicit -> Vec<char> { SeparatedCustom<char; 'x', ';'> => self, }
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
