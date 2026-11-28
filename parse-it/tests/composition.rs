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
    mod external {
        type Lexer = parse_it::CharLexer;

        extern parser Pair -> char = super::pair;
        #[consumes_input]
        extern parser Lying = super::no_progress;

        pub Wrapped -> char {
            Pair => self,
            '(' @'x' ')' => self,
        }

        pub Bad -> () { Lying => self, }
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
