//! A Python subset with borrowed names, suites, and virtual indentation tokens.

use parse_it::{parse_it, LexError, LexErrorKind, LexIt, LexerInput, ParseIt, Span};

#[derive(Debug)]
pub enum Token<'src> {
    Name(&'src str),
    Integer(&'src str),
    Punctuation,
    Whitespace,
    Comment,
    Newline,
    Indent,
    Dedent,
}

pub struct Layout {
    raw: lex::Raw,
    indents: Vec<usize>,
    line_start: bool,
    pending_dedents: usize,
}

impl LexIt for Layout {
    type Token<'src> = Token<'src>;

    fn new() -> Self {
        Self {
            raw: lex::Raw::new(),
            indents: vec![0],
            line_start: true,
            pending_dedents: 0,
        }
    }

    fn try_next<'src>(
        &mut self,
        input: &mut LexerInput<'src>,
    ) -> Result<Option<Token<'src>>, LexError> {
        loop {
            if self.pending_dedents > 0 {
                self.pending_dedents -= 1;
                input.virtual_token();
                return Ok(Some(Token::Dedent));
            }

            if self.line_start {
                let start = input.offset();
                let tail = &input.source()[start..];
                let width = tail.bytes().take_while(|byte| *byte == b' ').count();
                let text = &tail[width..];
                for _ in 0..width {
                    input.bump();
                }
                self.line_start = false;

                if !text.is_empty() && !text.starts_with(['#', '\r', '\n']) {
                    let current = *self.indents.last().unwrap();
                    if width > current {
                        self.indents.push(width);
                        input.virtual_token();
                        return Ok(Some(Token::Indent));
                    }
                    if width < current {
                        let Some(level) = self.indents.iter().rposition(|indent| *indent == width)
                        else {
                            return Err(LexError::new(
                                LexErrorKind::Custom,
                                Span {
                                    start,
                                    end: start + width,
                                },
                            )
                            .with_message("indentation must return to an enclosing level")
                            .unrecoverable());
                        };
                        self.pending_dedents = self.indents.len() - level - 1;
                        self.indents.truncate(level + 1);
                        continue;
                    }
                }
            }

            match self.raw.try_next(input)? {
                Some(Token::Whitespace | Token::Comment) => {}
                Some(Token::Newline) => {
                    self.line_start = true;
                    return Ok(Some(Token::Newline));
                }
                None if self.indents.len() > 1 => {
                    self.indents.pop();
                    input.virtual_token();
                    return Ok(Some(Token::Dedent));
                }
                token => return Ok(token),
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Statement<'src> {
    Assign {
        name: &'src str,
        value: i64,
    },
    If {
        condition: &'src str,
        suite: Vec<Self>,
    },
    Pass,
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Raw -> Token<'src> {
            r" +" => Token::Whitespace,
            r"#[^\r\n]*" => Token::Comment,
            r"\r?\n" => Token::Newline,
            r"[a-zA-Z_][a-zA-Z_0-9]*" => Token::Name(self),
            r"[0-9]+" => Token::Integer(self),
            r"[:=]" => Token::Punctuation,
        }
    }

    #[parser]
    mod grammar {
        use super::{Statement, Token};

        type Lexer = super::Layout;
        include!("examples/python/statements.pit");
    }
}

fn main() -> Result<(), parse_it::Error> {
    let source = "if enabled:\n    count = 2\n    pass\nready = 1\n";
    let module = grammar::Module::default().parse(source)?;
    println!("{module:#?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_indentation_survives_backtracking_and_closes_at_eof() {
        let source = "if x:\n    # comment\n\n    if y:\n        pass\n    answer = 42\n    pass";
        let parser = grammar::Module::default();
        parser.check(source).unwrap();
        assert_eq!(
            parser.parse(source).unwrap(),
            [Statement::If {
                condition: "x",
                suite: vec![
                    Statement::If {
                        condition: "y",
                        suite: vec![Statement::Pass]
                    },
                    Statement::Assign {
                        name: "answer",
                        value: 42
                    },
                    Statement::Pass,
                ],
            }]
        );
        let tree = parser.parse_syntax(source);
        assert!(tree.is_complete());
        assert!(tree.dependency().consumed.end.get() > 12);
        let malformed = parser.parse("if x:\n    pass\n  pass\n").unwrap_err();
        assert_eq!(malformed.kind(), parse_it::ErrorKind::Lexical);
        assert_eq!(malformed.found("if x:\n    pass\n  pass\n"), Some("  "));
    }
}
