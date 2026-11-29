use std::sync::OnceLock;

use parse_it::{parse_it, LexError, LexErrorKind, LexIt, LexerInput};

#[derive(Debug)]
pub enum Token<'src> {
    Punct,
    Name(&'src str),
    Number(&'src str),
    String(&'src str),
}

parse_it! {
    #[lexer]
    mod fixed {
        use super::Token;

        pub Tokens -> Token<'src> {
            r"and|break|do|else|elseif|end|false|for|function|goto|if|in|local|nil|not|or|repeat|return|then|true|until|while" => Token::Punct,
            r"[A-Za-z_][A-Za-z_0-9]*" => Token::Name(self),
            r"\.\.\.|::|//|<<|>>|<=|>=|==|~=|\.\.|[-+*/%^#&~|<>=(){}\[\];:,.]" => Token::Punct,
        }
    }
}

pub struct Lua;

impl LexIt for Lua {
    type Token<'src> = Token<'src>;

    fn new() -> Self {
        Self
    }

    fn try_next<'src>(
        &mut self,
        input: &mut LexerInput<'src>,
    ) -> Result<Option<Self::Token<'src>>, LexError> {
        loop {
            let start = input.offset();
            let tail = &input.source()[start..];
            let bytes = tail.as_bytes();
            if tail.is_empty() {
                return Ok(None);
            }
            if start == 0 && tail.starts_with('\u{feff}') {
                input.bump();
                continue;
            }
            if (start == 0 || (start == 3 && input.source().starts_with('\u{feff}')))
                && tail.starts_with('#')
            {
                advance(input, line_end(tail));
                continue;
            }
            let space = bytes.iter().take_while(|&&byte| lua_space(byte)).count();
            if space != 0 {
                advance(input, space);
                continue;
            }
            if let Some(comment) = tail.strip_prefix("--") {
                if let Some(level) = long_open(comment) {
                    scan_long(input, tail, 2, level)?;
                } else {
                    advance(input, line_end(tail));
                }
                continue;
            }
            if let Some(level) = long_open(tail) {
                let raw = scan_long(input, tail, 0, level)?;
                return Ok(Some(Token::String(raw)));
            }
            if tail.starts_with("[=") {
                advance(input, 2);
                return Err(invalid(input, "invalid long string opener"));
            }
            if matches!(bytes[0], b'\'' | b'"') {
                match short_end(bytes) {
                    Ok(end) => {
                        advance(input, end);
                        return Ok(Some(Token::String(input.lexeme())));
                    }
                    Err((end, message)) => {
                        let mut end = end.min(tail.len());
                        while !tail.is_char_boundary(end) {
                            end += 1;
                        }
                        advance(input, end);
                        return Err(invalid(input, message));
                    }
                }
            }
            if bytes[0].is_ascii_digit()
                || (bytes[0] == b'.' && bytes.get(1).is_some_and(u8::is_ascii_digit))
            {
                let end = numeral_end(bytes);
                advance(input, end);
                if valid_numeral(input.lexeme()) {
                    return Ok(Some(Token::Number(input.lexeme())));
                }
                return Err(invalid(input, "malformed Lua numeral"));
            }
            return fixed::Tokens::new().try_next(input);
        }
    }
}

fn lua_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn line_end(input: &str) -> usize {
    input.find(['\n', '\r']).unwrap_or(input.len())
}

fn advance(input: &mut LexerInput<'_>, bytes: usize) {
    let start = input.offset();
    let end = start + bytes;
    while input.offset() < end {
        input.bump();
    }
    input.finish_token(start);
}

fn invalid(input: &LexerInput<'_>, message: &'static str) -> LexError {
    LexError::new(LexErrorKind::InvalidLiteral, input.span()).with_message(message)
}

fn long_open(source: &str) -> Option<usize> {
    let rest = source.strip_prefix('[')?;
    let level = rest.bytes().take_while(|&byte| byte == b'=').count();
    (rest.as_bytes().get(level) == Some(&b'[')).then_some(level)
}

fn scan_long<'src>(
    input: &mut LexerInput<'src>,
    tail: &'src str,
    leading: usize,
    level: usize,
) -> Result<&'src str, LexError> {
    let body = leading + level + 2;
    let bytes = tail.as_bytes();
    let mut index = body;
    while let Some(relative) = bytes[index..].iter().position(|&byte| byte == b']') {
        index += relative + 1;
        let equals = bytes[index..]
            .iter()
            .take_while(|&&byte| byte == b'=')
            .count();
        if equals == level && bytes.get(index + equals) == Some(&b']') {
            advance(input, index + equals + 1);
            return Ok(input.lexeme());
        }
        index += equals;
    }
    advance(input, tail.len());
    Err(LexError::new(LexErrorKind::UnterminatedToken, input.span())
        .with_message("unfinished long string or comment"))
}

fn short_end(bytes: &[u8]) -> Result<usize, (usize, &'static str)> {
    let quote = bytes[0];
    let mut index = 1;
    while let Some(&byte) = bytes.get(index) {
        index += 1;
        match byte {
            byte if byte == quote => return Ok(index),
            b'\r' | b'\n' => return Err((index, "unescaped line ending in Lua string")),
            b'\\' => {
                let Some(&escaped) = bytes.get(index) else {
                    break;
                };
                index += 1;
                match escaped {
                    b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'\\' | b'"' | b'\'' => {}
                    b'\r' | b'\n' => {
                        if bytes.get(index).is_some_and(|&next| {
                            (next == b'\r' || next == b'\n') && next != escaped
                        }) {
                            index += 1;
                        }
                    }
                    b'z' => {
                        index += bytes[index..]
                            .iter()
                            .take_while(|&&byte| lua_space(byte))
                            .count();
                    }
                    b'x' => {
                        let end = index + 2;
                        if !bytes
                            .get(index..end)
                            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
                        {
                            return Err((index, "expected two hexadecimal escape digits"));
                        }
                        index = end;
                    }
                    b'u' => {
                        if bytes.get(index) != Some(&b'{') {
                            return Err((index, "expected '{' in Unicode escape"));
                        }
                        index += 1;
                        let start = index;
                        let mut value = 0_u32;
                        while let Some(digit) = bytes
                            .get(index)
                            .and_then(|&byte| char::from(byte).to_digit(16))
                        {
                            value = value
                                .checked_mul(16)
                                .and_then(|n| n.checked_add(digit))
                                .filter(|&n| n <= 0x7fff_ffff)
                                .ok_or((index + 1, "Lua Unicode escape exceeds 31 bits"))?;
                            index += 1;
                        }
                        if index == start || bytes.get(index) != Some(&b'}') {
                            return Err((
                                index,
                                "expected hexadecimal digits and '}' in Unicode escape",
                            ));
                        }
                        index += 1;
                    }
                    digit if digit.is_ascii_digit() => {
                        let mut value = u16::from(digit - b'0');
                        for _ in 0..2 {
                            let Some(&digit) =
                                bytes.get(index).filter(|digit| digit.is_ascii_digit())
                            else {
                                break;
                            };
                            value = value * 10 + u16::from(digit - b'0');
                            index += 1;
                        }
                        if value > 255 {
                            return Err((index, "Lua decimal escape exceeds 255"));
                        }
                    }
                    _ => return Err((index, "invalid Lua escape")),
                }
            }
            _ => {}
        }
    }
    Err((bytes.len(), "unfinished Lua short string"))
}

fn numeral_end(bytes: &[u8]) -> usize {
    let hex = bytes.starts_with(b"0x") || bytes.starts_with(b"0X");
    let mut end = if hex { 2 } else { 0 };
    let exponents = if hex { b"pP" } else { b"eE" };
    while let Some(&byte) = bytes.get(end) {
        if exponents.contains(&byte) {
            end += 1;
            if bytes
                .get(end)
                .is_some_and(|&byte| byte == b'+' || byte == b'-')
            {
                end += 1;
            }
        } else if byte.is_ascii_hexdigit() || byte == b'.' {
            end += 1;
        } else {
            if byte.is_ascii_alphabetic() || byte == b'_' {
                end += 1;
            }
            break;
        }
    }
    end
}

fn valid_numeral(text: &str) -> bool {
    static NUMERAL: OnceLock<regex_automata::meta::Regex> = OnceLock::new();
    NUMERAL
        .get_or_init(|| {
            regex_automata::meta::Regex::new(concat!(
            r"\A(?:0[xX](?:[0-9a-fA-F]+(?:\.[0-9a-fA-F]*)?|\.[0-9a-fA-F]+)(?:[pP][+-]?[0-9]+)?|",
            r"(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)\z"
        )).expect("valid Lua numeral pattern")
        })
        .is_match(text)
}
