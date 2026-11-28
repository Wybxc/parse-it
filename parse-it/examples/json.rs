use std::collections::HashMap;

use parse_it::ParseIt;

#[derive(Clone, Debug)]
pub enum JsonValue {
    Number(f64),
    String(String),
    Boolean(bool),
    Null,
    Array(Vec<JsonValue>),
    Object(HashMap<String, JsonValue>),
}

parse_it::parse_it! {
    #[lexer]
    mod lex {
        #[derive(Debug)]
        pub enum Token {
            Number(f64),
            String(String),
            Keyword,
            Punct,
        }

        impl parse_it::lexer::TryConvert<String> for Token {
            fn try_convert(&self) -> Option<String> {
                match self {
                    Self::String(value) => Some(value.clone()),
                    _ => None,
                }
            }
        }

        pub Initial -> Token {
            r"\s+" => continue, // Skip whitespace
            Number => Token::Number(self),
            "\"" => {
                let mut buf = String::new();
                while lex!(StringLit(&mut buf)).is_some() {}
                Token::String(buf)
            },
            "true" => Token::Keyword,
            "false" => Token::Keyword,
            "null" => Token::Keyword,
            r"\[" => Token::Punct,
            r"\]" => Token::Punct,
            r"\{" => Token::Punct,
            r"\}" => Token::Punct,
            r"," => Token::Punct,
            r":" => Token::Punct,
        }

        Number -> f64 {
            r"-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?" => self.parse().unwrap(),
        }

        StringLit(buf: &mut String) {
            "\"" => break,
            r"\\n" => buf.push('\n'),
            r"\\t" => buf.push('\t'),
            r#"\\\""# => buf.push('"'),
            r"\\\\" => buf.push('\\'),
            r"\\/" => buf.push('/'),
            r"\\b" => buf.push('\x08'),
            r"\\f" => buf.push('\x0C'),
            r"\\r" => buf.push('\r'),
            r#"[^\"\\]"# => buf.push_str(self),
        }
    }

    #[parser]
    mod parse {
        use super::JsonValue;
        use super::lex::Token;

        type Lexer = super::lex::Initial;

        Object -> JsonValue {
            Delimited<'{', Separated<Member, ','>, '}'> =>
                JsonValue::Object(self.into_iter().collect()),
        }

        Member -> (String, JsonValue) {
            Key ':' Value => self,
        }

        Array -> JsonValue {
            Delimited<'[', Separated<Value, ','>, ']'> => JsonValue::Array(self),
        }

        Key -> String {
            <String> => self
        }

        pub Value -> JsonValue {
            Token::Number(i) => JsonValue::Number(i),
            <String> => JsonValue::String(self),
            &Token::Keyword "true" => JsonValue::Boolean(true),
            &Token::Keyword "false" => JsonValue::Boolean(false),
            &Token::Keyword "null" => JsonValue::Null,
            Object => self,
            Array => self,
        }
    }
}

pub fn parser() -> impl for<'src> ParseIt<Output<'src> = JsonValue> {
    parse::Value::default()
}

fn main() {
    let input = r#"{"name": "Alice", "age": 30, "is_student": false, "courses": ["Math", "Science"], "address": null}"#;

    let parser = parser();
    let json = parser.parse(input).unwrap();
    println!("{json:#?}");
}
