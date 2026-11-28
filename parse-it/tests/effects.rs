use parse_it::{
    parse_it, CloneState, DeferredState, JournalState, TransactionalState, TruncateState,
};

pub struct Language {
    mode_a: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Declaration<'src> {
    Typedef(&'src str),
    Variable(&'src str, &'src str),
}

pub enum Token<'src> {
    Word(&'src str),
    Punct,
}

parse_it! {
    #[parser]
    mod contextual {
        type Lexer = parse_it::CharLexer;
        type Context = super::Language;

        pub Mode -> &'static str {
            'a' if context.mode_a => "enabled",
            'a' => "default",
        }
    }

    #[parser]
    mod transaction {
        type Lexer = parse_it::CharLexer;
        type State = parse_it::TruncateState<char>;

        pub Program -> char {
            ch:Record '!' => ch,
            ch:Record '?' => ch,
        }

        pub Statements -> Vec<char> { Statement* => self, }

        #[recover(until(';'), with = { state.push('?'); '?' })]
        Statement -> char { letter:Record ';' => letter, }

        Record -> char {
            value:<char> if value.is_ascii_alphabetic() => {
                state.push(value);
                value
            },
        }
    }

    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"[a-zA-Z_]\w*" => Token::Word(self),
            ";" => Token::Punct,
        }
    }

    #[parser]
    mod declarations {
        use super::{Declaration, Token};
        type Lexer = super::lex::Tokens;
        type RecognitionState = parse_it::CloneState<Vec<String>>;

        pub File -> Vec<Declaration<'src>> { Decl* => self, }

        Decl -> Declaration<'src> {
            "typedef" "int" name:Ident ';' => {
                recognition.push(name.to_owned());
                Declaration::Typedef(name)
            },
            ty:Ident name:Ident ';' if recognition.iter().any(|known| known == ty) =>
                Declaration::Variable(ty, name),
        }

        Ident -> &'src str { Token::Word(name) => name, }
    }
}

#[test]
fn context_controls_selection_for_emit_and_check() {
    let parser = contextual::Mode::default();
    assert_eq!(
        parser
            .parse_with_context("a", &Language { mode_a: true })
            .unwrap(),
        "enabled"
    );
    assert_eq!(
        parser
            .parse_with_context("a", &Language { mode_a: false })
            .unwrap(),
        "default"
    );
    assert!(parser
        .check_with_context("a", &Language { mode_a: true })
        .is_ok());
    assert!(parser
        .check_with_context("x", &Language { mode_a: true })
        .is_err());
}

#[test]
fn nested_state_rolls_back_losing_branches_and_failed_complete_parses() {
    let parser = transaction::Program::default();
    let mut state = TruncateState::default();
    assert_eq!(parser.parse_with_state("a?", &mut state).unwrap(), 'a');
    assert_eq!(state.as_slice(), &['a']);

    assert!(parser.parse_with_state("b?extra", &mut state).is_err());
    assert_eq!(state.as_slice(), &['a']);

    assert!(parser.check_with_state("c?", &mut state).is_ok());
    assert_eq!(state.as_slice(), &['a']);

    let report =
        transaction::Statements::default().parse_recovering_with_state("b;?;c;", &mut state);
    assert_eq!(report.output, Some(vec!['b', '?', 'c']));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(state.as_slice(), &['a', 'b', '?', 'c']);
}

#[test]
fn recognition_mutations_affect_later_rules_and_stay_speculative_in_check() {
    let parser = declarations::File::default();
    let mut types = CloneState::<Vec<String>>::default();

    let source = "typedef int T; T x;";
    parser.check_with_recognition(source, &mut types).unwrap();
    assert!(types.is_empty());
    let syntax = parser.parse_syntax_with_recognition(source, &mut types);
    assert!(syntax.is_complete());
    assert!(syntax.diagnostics().is_empty());
    assert!(types.is_empty());
    assert!(parser.check_with_recognition("T x;", &mut types).is_err());

    assert_eq!(
        parser.parse_with_recognition(source, &mut types).unwrap(),
        [Declaration::Typedef("T"), Declaration::Variable("T", "x")],
    );
    assert_eq!(types.as_slice(), &["T"]);
    assert!(parser
        .parse_with_recognition("typedef int U; Missing x;", &mut types)
        .is_err());
    assert_eq!(types.as_slice(), &["T"]);
    assert!(parser.check_with_recognition("T x;", &mut types).is_ok());
}

#[test]
fn journal_and_deferred_policies_keep_outer_marks_active() {
    let mut journal = JournalState::new(0);
    let outer = journal.checkpoint();
    journal.edit(|value| *value += 1, |value| *value -= 1);
    let inner = journal.checkpoint();
    journal.edit(|value| *value += 2, |value| *value -= 2);
    journal.commit(inner);
    assert_eq!(*journal.get(), 3);
    journal.rollback(outer);
    assert_eq!(*journal.get(), 0);

    let mut deferred = DeferredState::new(0);
    let outer = deferred.checkpoint();
    deferred.defer(|value| *value += 1);
    let inner = deferred.checkpoint();
    deferred.defer(|value| *value += 2);
    deferred.commit(inner);
    assert_eq!(*deferred.get(), 0);
    deferred.commit(outer);
    assert_eq!(*deferred.get(), 3);
}
