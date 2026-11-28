//! A TOML subset with dotted keys, tables, literal strings, integers and arrays.

use parse_it::{parse_it, ParseIt};

pub enum Token<'src> {
    Key(&'src str),
    Quoted(&'src str),
    Integer(&'src str),
    Mark,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Value<'src> {
    Text(&'src str),
    Integer(i64),
    Boolean(bool),
    Array(Vec<Self>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line<'src> {
    Section(Vec<&'src str>),
    Pair {
        key: Vec<&'src str>,
        value: Value<'src>,
    },
    Blank,
    Invalid,
}

parse_it! {
    #[lexer]
    mod lex {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"[ \t]+|#[^\r\n]*" => continue,
            r"\r?\n" => Token::Mark,
            r"'[^'\r\n]*'" => Token::Quoted(&self[1..self.len() - 1]),
            r"[+-]?[0-9]+" => Token::Integer(self),
            r"[A-Za-z_][A-Za-z_0-9-]*" => Token::Key(self),
            r"[\[\].,=]" => Token::Mark,
        }
    }

    #[parser]
    mod grammar {
        use super::{Line, Token, Value};
        type Lexer = super::lex::Tokens;

        pub Document -> Vec<Line<'src>> { Line* => self, }

        #[recover(until('\n', "\r\n"), with = Line::Invalid)]
        Line -> Line<'src> {
            '[' key:Separated1<Key, '.'> ']' LineEnd => Line::Section(key),
            key:Separated1<Key, '.'> '=' value:Value LineEnd => Line::Pair { key, value },
            Newline => Line::Blank,
        }

        LineEnd -> () { Newline => (), end => (), }
        Newline -> () { ['\n' | "\r\n"] => (), }

        Key -> &'src str {
            Token::Key(value) => value,
            Token::Quoted(value) => value,
        }

        Value -> Value<'src> {
            '[' SeparatedTrailing<Value, ','> ']' => Value::Array(self),
            "true" => Value::Boolean(true),
            "false" => Value::Boolean(false),
            Token::Quoted(value) => Value::Text(value),
            Token::Integer(value) =>? value.parse::<i64>().map(Value::Integer),
        }
    }
}

fn main() -> Result<(), parse_it::Error> {
    let source = "[server]\nhost = 'example.com'\nports = [80, 443,]\n";
    let document = grammar::Document::default().parse(source)?;
    println!("{document:#?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrows_quoted_values_and_recovers_at_line_boundaries() {
        let source = String::from(
            "[server.cache]\r\nhost = 'é' # preserved by the CST\r\nports = [1, -2,]\r\n",
        );
        let parser = grammar::Document::default();
        parser.check(&source).unwrap();
        let lines = parser.parse(&source).unwrap();
        let Line::Pair {
            value: Value::Text(name),
            ..
        } = &lines[1]
        else {
            panic!("expected the host setting");
        };
        assert_eq!(*name, "é");
        assert_eq!(name.as_ptr(), source[source.find('é').unwrap()..].as_ptr());
        let report = parser.parse_recovering("a = @\r\nb = true\r\n");
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.output.unwrap(),
            [
                Line::Invalid,
                Line::Pair {
                    key: vec!["b"],
                    value: Value::Boolean(true)
                }
            ]
        );
    }
}
