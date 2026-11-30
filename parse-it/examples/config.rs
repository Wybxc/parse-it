use parse_it::{parse_it, ParseIt};

pub enum Token<'src> {
    Name(&'src str),
    Number(&'src str),
    Punctuation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Expr<'src> {
    Name(&'src str),
    Number(u32),
    Add(Box<Self>, Box<Self>),
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"[a-z_][a-z_0-9]*" => Token::Name(self),
            r"[0-9]+" => Token::Number(self),
            r"[+=();]" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::{Expr, Token};

        type Lexer = super::lex::Tokens;

        pub Config -> Vec<(&'src str, Expr<'src>)> { Entries<Setting> => self, }

        Entries<Item> -> Vec<Item::Output> { SeparatedTrailing<Item, ';'> => self, }
        Setting -> (&'src str, Expr<'src>) { Token::Name(name) '=' ^ value:Sum => (name, value), }

        Sum -> Expr<'src> {
            lhs:Sum '+' ^ rhs:Atom => Expr::Add(Box::new(lhs), Box::new(rhs)),
            Atom => self,
        }

        #[label("an identifier, integer, or parenthesized expression")]
        Atom -> Expr<'src> {
            Token::Name(name) => Expr::Name(name),
            Token::Number(digits) =>? digits.parse::<u32>().map(Expr::Number),
            '(' Sum ')' => self,
        }
    }
}

fn main() {
    let parser = grammar::Config::default();
    let source = "base = 2; total = base + 3 + 4";
    println!("{:#?}", parser.parse(source).unwrap());

    let incomplete = "total = base + ";
    let error = parser.parse(incomplete).unwrap_err();
    println!("{}", error.diagnostic().render(incomplete));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_borrowed_names_and_groups_addition_on_the_left() {
        let source = "base = 2; total = base + 3 + 4".to_owned();
        let parsed = grammar::Config::default().parse(&source).unwrap();
        assert_eq!(parsed[0], ("base", Expr::Number(2)));
        assert_eq!(parsed[0].0.as_ptr(), source.as_ptr());
        assert_eq!(
            parsed[1],
            (
                "total",
                Expr::Add(
                    Box::new(Expr::Add(
                        Box::new(Expr::Name("base")),
                        Box::new(Expr::Number(3))
                    )),
                    Box::new(Expr::Number(4))
                )
            )
        );
    }

    #[test]
    fn points_to_a_missing_operand_and_reports_integer_overflow() {
        let parser = grammar::Config::default();
        let incomplete = "total = base + ";
        let error = parser.parse(incomplete).unwrap_err();
        assert_eq!(error.span.start, incomplete.len());
        assert!(error.diagnostic().render(incomplete).contains("integer"));
        let overflow = parser.parse("total = 4294967296").unwrap_err();
        assert_eq!(overflow.kind(), parse_it::ErrorKind::Semantic);
        assert!(parser.check("total = 4294967296").is_err());
    }
}
