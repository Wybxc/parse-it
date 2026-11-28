//! A C declaration subset where typedef names change recognition.

use std::collections::BTreeSet;

use parse_it::{parse_it, CloneState};

pub enum Token<'src> {
    Word(&'src str),
    Integer(&'src str),
    Punctuation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Declarator<'src> {
    Name(&'src str),
    Pointer(Box<Self>),
    Array { inner: Box<Self>, length: usize },
}

impl<'src> Declarator<'src> {
    fn name(&self) -> &'src str {
        match self {
            Self::Name(name) => name,
            Self::Pointer(inner) | Self::Array { inner, .. } => inner.name(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Declaration<'src> {
    pub typedef: bool,
    pub base: &'src str,
    pub declarator: Declarator<'src>,
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+|//[^\n]*" => continue,
            r"[a-zA-Z_][a-zA-Z_0-9]*" => Token::Word(self),
            r"[0-9]+" => Token::Integer(self),
            r"[;*()\[\]]" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::{CloneState, Declaration, Declarator, BTreeSet, Token};
        type Lexer = super::lex::Tokens;
        type RecognitionState = CloneState<BTreeSet<String>>;

        pub TranslationUnit -> Vec<Declaration<'src>> { Declaration* => self, }

        Declaration -> Declaration<'src> {
            "typedef" ^ base:TypeSpecifier declarator:Declarator ';' => {
                recognition.insert(declarator.name().to_owned());
                Declaration { typedef: true, base, declarator }
            },
            base:TypeSpecifier declarator:Declarator ';' =>
                Declaration { typedef: false, base, declarator },
        }

        #[label("type specifier")]
        TypeSpecifier -> &'src str {
            @"int" => self,
            name:Identifier if recognition.contains(name) => name,
        }

        Declarator -> Declarator<'src> {
            inner:Declarator '[' length:Length ']' =>
                Declarator::Array { inner: Box::new(inner), length },
            '*' Declarator => Declarator::Pointer(Box::new(self)),
            '(' Declarator ')' => self,
            Identifier => Declarator::Name(self),
        }

        #[label("identifier")]
        Identifier -> &'src str {
            Token::Word(word) if !matches!(word, "int" | "typedef") => word,
        }

        Length -> usize { Token::Integer(text) =>? text.parse(), }
    }
}

fn main() -> Result<(), parse_it::Error> {
    let mut types = CloneState::default();
    let source = "typedef int Element; Element (*table)[4];";
    let file = grammar::TranslationUnit::default().parse_with_recognition(source, &mut types)?;
    println!("{file:#?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typedef_names_participate_in_checks_and_declarators_keep_precedence() {
        let parser = grammar::TranslationUnit::default();
        let mut types = CloneState::default();
        let source = "typedef int T; T (*x)[4][2];";

        assert!(parser.check_with_recognition("T x;", &mut types).is_err());
        parser.check_with_recognition(source, &mut types).unwrap();
        assert!(types.is_empty());
        let declarations = parser.parse_with_recognition(source, &mut types).unwrap();
        assert!(types.contains("T"));
        assert_eq!(
            declarations[1].declarator,
            Declarator::Array {
                length: 2,
                inner: Box::new(Declarator::Array {
                    length: 4,
                    inner: Box::new(Declarator::Pointer(Box::new(Declarator::Name("x")))),
                }),
            }
        );
        assert!(parser
            .parse_with_recognition("typedef int U; U (*failure)[", &mut types)
            .is_err());
        assert!(!types.contains("U"));
    }
}
