//! JSON syntax and a borrowing value model based on RFC 8259.

use std::borrow::Cow;

use parse_it::{parse_it, ParseIt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonValue<'src> {
    Number(&'src str),
    String(Cow<'src, str>),
    Boolean(bool),
    Null,
    Array(Vec<Self>),
    Object(Vec<(Cow<'src, str>, Self)>),
}

fn hex_unit(text: &str) -> Result<(u16, &str), &'static str> {
    let (hex, tail) = text
        .split_at_checked(4)
        .ok_or("expected four hexadecimal digits")?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("expected four hexadecimal digits");
    }
    let unit = u16::from_str_radix(hex, 16).map_err(|_| "invalid Unicode escape")?;
    Ok((unit, tail))
}

fn unicode_escape(text: &str) -> Result<(char, &str), &'static str> {
    let (first, tail) = hex_unit(text)?;
    let (value, tail) = match first {
        0xd800..=0xdbff => {
            let rest = tail.strip_prefix("\\u").ok_or("missing low surrogate")?;
            let (second, tail) = hex_unit(rest)?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err("expected a low surrogate");
            }
            let value =
                0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00);
            (value, tail)
        }
        0xdc00..=0xdfff => return Err("unexpected low surrogate"),
        _ => (u32::from(first), tail),
    };
    Ok((
        char::from_u32(value).ok_or("invalid Unicode scalar value")?,
        tail,
    ))
}

fn visit_escapes(mut text: &str, mut emit: impl FnMut(&str, char)) -> Result<&str, &'static str> {
    while let Some((plain, tail)) = text.split_once('\\') {
        let mut chars = tail.chars();
        let tag = chars.next().ok_or("incomplete escape")?;
        text = chars.as_str();
        let escaped = match tag {
            '"' | '\\' | '/' => tag,
            'b' => '\u{0008}',
            'f' => '\u{000c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let (escaped, tail) = unicode_escape(text)?;
                text = tail;
                escaped
            }
            _ => return Err("invalid JSON escape"),
        };
        emit(plain, escaped);
    }
    Ok(text)
}

fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut decoded = String::with_capacity(text.len());
    let tail = visit_escapes(text, |plain, escaped| {
        decoded.push_str(plain);
        decoded.push(escaped);
    })
    .expect("the lexer validated this token's escapes");
    decoded.push_str(tail);
    Cow::Owned(decoded)
}

parse_it! {
    #[lexer]
    mod lex {
        pub enum Token<'src> {
            Number(&'src str),
            Text(&'src str),
            Keyword,
            Punct,
        }

        fn checked_text(raw: &str) -> Result<Token<'_>, &'static str> {
            let interior = &raw[1..raw.len() - 1];
            visit_escapes(interior, |_, _| {})?;
            Ok(Token::Text(interior))
        }

        use super::visit_escapes;

        pub Initial -> Token<'src> {
            r"[ \t\r\n]+" => continue,
            r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?" => Token::Number(self),
            r#""(?:[^"\\\x00-\x1F]|\\(?:["\\/bfnrt]|u[0-9A-Fa-f]{4}))*""# =>? checked_text(self),
            "true|false|null" => Token::Keyword,
            r"[\[\]{},:]" => Token::Punct,
        }
    }

    #[parser]
    mod grammar {
        use std::borrow::Cow;
        use super::{decode, JsonValue};
        use super::lex::Token;
        type Lexer = super::lex::Initial;

        mod strings {
            use super::{decode, Cow, Token};

            #[label("JSON string")]
            pub StringValue -> Cow<'src, str> {
                Token::Text(text) => decode(text),
            }
        }

        mod collections {
            pub CommaItems<Item> -> Vec<Item::Output> {
                Separated<Item, ','> => self,
            }
        }

        mod arrays {
            use super::collections::CommaItems;
            use super::{JsonValue, Value};
            pub Array -> JsonValue<'src> {
                Delimited<'[', CommaItems<Value>, ']'> => JsonValue::Array(self),
            }
        }

        mod objects {
            use super::collections::CommaItems;
            use super::strings::StringValue;
            use super::{Cow, JsonValue, Value};
            pub Object -> JsonValue<'src> {
                Delimited<'{', CommaItems<Member>, '}'> => JsonValue::Object(self),
            }
            Member -> (Cow<'src, str>, JsonValue<'src>) {
                StringValue ':' Value => self,
            }
        }

        use arrays::Array;
        use objects::Object;
        use strings::StringValue;

        pub Value -> JsonValue<'src> {
            Token::Number(raw) => JsonValue::Number(raw),
            StringValue => JsonValue::String(self),
            "true" => JsonValue::Boolean(true),
            "false" => JsonValue::Boolean(false),
            "null" => JsonValue::Null,
            Object => self,
            Array => self,
        }
    }
}

pub fn parser() -> impl for<'src> ParseIt<Output<'src> = JsonValue<'src>> {
    grammar::Value::default()
}

fn main() -> Result<(), parse_it::Error> {
    let input = r#"{"name":"Alice","age":30,"courses":["Math","Science"],"is_student":false}"#;
    let parsed = parser().parse(input)?;
    println!("{parsed:#?}");
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn preserves_borrowed_content_and_decodes_unicode_escape_pairs() {
        use super::{parser, Cow, JsonValue, ParseIt};

        let parser = parser();
        let source = String::from(r#"["é","\uD834\uDD1E",1e+400]"#);
        let value = parser.parse(&source).unwrap();
        let JsonValue::Array(values) = value else {
            panic!("expected an array");
        };
        assert_eq!(
            values,
            [
                JsonValue::String(Cow::Borrowed("é")),
                JsonValue::String(Cow::Owned("𝄞".into())),
                JsonValue::Number("1e+400"),
            ]
        );
        let JsonValue::String(Cow::Borrowed(value)) = values[0] else {
            panic!("expected a borrowed string");
        };
        assert_eq!(value.as_ptr(), source[source.find('é').unwrap()..].as_ptr());
        let JsonValue::Object(members) = parser.parse(r#"{"a":1,"a":2}"#).unwrap() else {
            panic!("expected an object");
        };
        assert_eq!(members.len(), 2);
    }

    #[test]
    fn checks_normative_lexical_and_structural_boundaries() {
        use super::ParseIt;

        let parser = super::parser();
        for text in [
            "true",
            "\tnull\r\n",
            "0",
            "-0",
            r#""\/\b\f\n\r\t\"\\\u0041""#,
            "[[],{}]",
        ] {
            assert!(parser.parse(text).is_ok(), "{text:?}");
            assert!(parser.check(text).is_ok(), "{text:?}");
        }
        for text in [
            "01",
            "1.",
            "1e",
            "+1",
            "١",
            "\u{00a0}true",
            "[1,]",
            "{1:2}",
            "\"\t\"",
            r#""\uD834""#,
            r#""\uDEAD""#,
            "null true",
        ] {
            assert!(parser.parse(text).is_err(), "{text:?}");
            assert!(parser.check(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn published_conformance_corpus() {
        use super::ParseIt;

        let Some(directory) = std::env::var_os("PARSE_IT_JSON_TEST_SUITE") else {
            return;
        };
        let suite = std::path::PathBuf::from(directory).join("test_parsing");
        let parser = super::parser();
        let mut accepted = 0;
        let mut rejected = 0;
        let mut failures = Vec::new();
        for entry in std::fs::read_dir(suite).expect("JSONTestSuite test_parsing directory") {
            let entry = entry.expect("a conformance fixture");
            let name = entry.file_name().to_string_lossy().into_owned();
            let expected = if name.starts_with("y_") {
                accepted += 1;
                true
            } else if name.starts_with("n_") {
                rejected += 1;
                false
            } else {
                continue;
            };
            let bytes = std::fs::read(entry.path()).expect("read conformance fixture");
            let matches = std::str::from_utf8(&bytes).is_ok_and(|text| {
                let parsed = parser.parse(text).is_ok();
                assert_eq!(parsed, parser.check(text).is_ok(), "{name}");
                parsed
            });
            if matches != expected {
                failures.push(name);
            }
        }
        assert!(
            accepted > 0 && rejected > 0,
            "the suite must have valid and invalid fixtures"
        );
        failures.sort();
        assert!(failures.is_empty(), "unexpected results: {failures:?}");
        eprintln!("JSONTestSuite passed {accepted} accepted and {rejected} rejected cases");
    }
}
