use parse_it::{parse_it, ParseIt, Spanned};

pub enum Token<'src> {
    Ident(&'src str),
    Number(&'src str),
    Punctuation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Expr<'src> {
    Number(u64),
    Ident(&'src str),
    Add(Box<Self>, Box<Self>),
    Call { callee: &'src str, args: Vec<Self> },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stmt<'src> {
    Let { name: &'src str, value: Expr<'src> },
    Expr(Expr<'src>),
    Error,
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"//[^\n]*" => continue,
            r"[a-zA-Z_]\w*" => Token::Ident(self),
            r"[0-9]+" => Token::Number(self),
            r"[+(),;=]" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::{Expr, Spanned, Stmt, Token};

        type Lexer = super::lex::Tokens;

        pub Program -> Vec<Spanned<Stmt<'src>>> {
            Spanned<Statement>* => self,
        }

        #[recover(until(';'), balanced('(', ')'), with = Stmt::Error)]
        Statement -> Stmt<'src> {
            "let" ^ name:Identifier '=' value:Expr ';' => Stmt::Let { name, value },
            Expr ';' => Stmt::Expr(self),
        }

        include!("examples/language/expression.pit");
    }
}

fn main() -> Result<(), parse_it::Error> {
    let program = grammar::Program::default();
    let source = "let x = f(1, 2) + 3;";
    program.check(source)?;
    let ast = program.parse(source)?;
    assert_eq!(
        ast[0].value,
        Stmt::Let {
            name: "x",
            value: Expr::Add(
                Box::new(Expr::Call {
                    callee: "f",
                    args: vec![Expr::Number(1), Expr::Number(2)]
                }),
                Box::new(Expr::Number(3)),
            ),
        }
    );

    let source = "let y = f(4; let z = 5;";
    let recovered = program.parse_recovering(source);
    assert_eq!(recovered.errors.len(), 1);
    assert_eq!(recovered.output.unwrap().len(), 2);
    let tree = program.parse_syntax(source);
    assert!(tree.is_complete());
    assert_eq!(tree.diagnostics().len(), 1);
    assert_eq!(tree.source(), source);

    println!("{ast:#?}");
    Ok(())
}
