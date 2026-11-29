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

#[cfg(test)]
mod tests {
    use super::*;
    use parse_it::{Diagnostic, GreenNode, Repair, Span, SyntaxElement};

    fn next(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed as usize
    }

    fn valid_span(source: &str, span: Span) {
        assert!(
            source.get(span.start..span.end).is_some(),
            "{source:?} {span:?}"
        );
    }

    fn check_diagnostic(source: &str, diagnostic: &Diagnostic) {
        valid_span(source, diagnostic.primary);
        for label in &diagnostic.labels {
            valid_span(source, label.span);
        }
        let span = match diagnostic.repair.as_ref() {
            Some(Repair::Insert { at, .. }) => *at,
            Some(Repair::Delete { span } | Repair::Replace { span, .. }) => *span,
            Some(Repair::Synchronize { skipped } | Repair::Custom { consumed: skipped }) => {
                *skipped
            }
            _ => return,
        };
        valid_span(source, span);
    }

    fn rebuild(source: &str, node: &GreenNode, leaves: &mut String) {
        for child in node.children() {
            match child {
                SyntaxElement::Node(node) => rebuild(source, node, leaves),
                SyntaxElement::Token(token) => {
                    leaves.push_str(&source[token.span.start..token.span.end])
                }
                SyntaxElement::Error(error) => check_diagnostic(source, error),
            }
        }
    }

    #[test]
    fn excessive_expression_nesting_uses_the_resource_limit() {
        let source = format!("let a = {}1{};", "(".repeat(300), ")".repeat(300));
        let parser = grammar::Program::default();
        let error = parser.check(&source).unwrap_err();
        assert_eq!(error.kind(), parse_it::ErrorKind::ResourceLimit);
        assert_eq!(parser.parse(&source).unwrap_err().kind(), error.kind());
    }

    #[test]
    fn fuzz_utf8_edits_agree_across_parse_check_recovery_and_syntax() {
        let parser = grammar::Program::default();
        let mut seed = std::env::var("PARSE_IT_FUZZ_SEED")
            .ok()
            .and_then(|seed| seed.parse().ok())
            .filter(|seed| *seed != 0)
            .unwrap_or(0xe41b_234a_18c7_78ef);
        let iterations = std::env::var("PARSE_IT_FUZZ_CASES")
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(2400);
        let alphabet = [
            'a', 'b', '(', ')', '+', ';', '=', '0', '9', ' ', '\n', 'é', '日', '🙂', '\0',
        ];
        for index in 0..iterations {
            let mut chars: Vec<_> = match index % 4 {
                0 => "let a = f(1, 2) + 3; let b = 5;".chars().collect(),
                1 => "f(1 + 2, 3; let a = (); g(2);".chars().collect(),
                2 => "let a = 99999999999999999999999999;".chars().collect(),
                _ => Vec::new(),
            };
            for _ in 0..next(&mut seed) % 18 {
                let i = next(&mut seed) % (chars.len() + 1);
                if i < chars.len() && next(&mut seed).is_multiple_of(3) {
                    chars.remove(i);
                } else {
                    chars.insert(i, alphabet[next(&mut seed) % alphabet.len()]);
                }
            }
            let source: String = chars.into_iter().collect();
            let strict = parser.parse(&source);
            assert_eq!(parser.check(&source).is_ok(), strict.is_ok(), "{source:?}");
            let report = parser.parse_recovering(&source);
            if let Ok(ast) = strict {
                assert_eq!(report.output.as_ref(), Some(&ast), "{source:?}");
                assert!(report.errors.is_empty(), "{source:?}");
            }
            let tree = parser.parse_syntax(&source);
            let mut boundaries = source.char_indices().map(|(i, _)| i).collect::<Vec<_>>();
            boundaries.push(source.len());
            let start = next(&mut seed) % boundaries.len();
            let end = start + next(&mut seed) % (boundaries.len() - start);
            let span = Span {
                start: boundaries[start],
                end: boundaries[end],
            };
            let mut edited = source.clone();
            let replacement = alphabet[next(&mut seed) % alphabet.len()];
            edited.replace_range(span.start..span.end, replacement.encode_utf8(&mut [0; 4]));
            let updated = tree
                .reparse_with(&edited, span, |source| parser.parse_syntax(source))
                .unwrap();
            let fresh = parser.parse_syntax(&edited);
            assert_eq!(updated.root(), fresh.root(), "{source:?} -> {edited:?}");
            assert_eq!(updated.diagnostics(), fresh.diagnostics());
            assert_eq!(updated.is_complete(), fresh.is_complete());

            assert_eq!(tree.is_complete(), report.output.is_some(), "{source:?}");
            assert_eq!(
                tree.diagnostics(),
                report
                    .errors
                    .iter()
                    .map(parse_it::Error::diagnostic)
                    .collect::<Vec<_>>(),
                "{source:?}"
            );
            for diagnostic in tree.diagnostics() {
                check_diagnostic(&source, diagnostic);
            }
            let mut leaves = String::new();
            rebuild(&source, tree.root(), &mut leaves);
            assert_eq!(leaves, source);
        }
    }
}
