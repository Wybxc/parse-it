//! Top-level CommonMark 0.31.2 fenced blocks and ATX headings, with raw inline text.

use std::borrow::Cow;

use parse_it::parse_it;

pub struct Options {
    pub fences: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Block<'src> {
    Text(&'src str),
    Heading {
        level: usize,
        contents: &'src str,
    },
    Code {
        language: &'src str,
        contents: Cow<'src, str>,
    },
}

fn heading_contents(tail: &str) -> &str {
    let content = tail.trim_end_matches([' ', '\t']);
    let prefix = content.trim_end_matches('#');
    if prefix.len() < content.len() && prefix.ends_with([' ', '\t']) {
        prefix.trim_matches([' ', '\t'])
    } else {
        content.trim_start_matches([' ', '\t'])
    }
}

struct Fence<'src> {
    marker: char,
    width: usize,
    indent: usize,
    language: &'src str,
}

fn code_contents(source: &str, indent: usize) -> Cow<'_, str> {
    let mut normalized = Cow::Borrowed(source);
    if source.contains(['\r', '\0']) {
        normalized = Cow::Owned(
            source
                .replace("\r\n", "\n")
                .replace('\r', "\n")
                .replace('\0', "\u{fffd}"),
        );
    }
    let has_indent = indent != 0
        && normalized
            .split_inclusive('\n')
            .any(|line| line.starts_with([' ', '\t']));
    let needs_final_newline = !normalized.is_empty() && !normalized.ends_with('\n');
    if !has_indent && !needs_final_newline {
        return normalized;
    }

    let mut contents = String::with_capacity(normalized.len());
    for line in normalized.split_inclusive('\n') {
        let spaces = line
            .bytes()
            .take(indent)
            .take_while(|&ch| ch == b' ')
            .count();
        let mut rest = &line[spaces..];
        if spaces < indent {
            if let Some(tail) = rest.strip_prefix('\t') {
                contents.extend(std::iter::repeat_n(' ', 4 - indent));
                rest = tail;
            }
        }
        contents.push_str(rest);
    }
    if needs_final_newline {
        contents.push('\n');
    }
    Cow::Owned(contents)
}

parse_it! {
    #[parser]
    #[parse_it(defer_actions = true)]
    mod grammar {
        use super::{code_contents, heading_contents, Block, Fence, Options};
        type Lexer = parse_it::CharLexer;
        type Context = Options;

        pub Document -> Vec<Block<'src>> { Block* => self, }

        Block -> Block<'src> {
            open:OpenFence contents:Lexeme<(!CloseFence(open.marker, open.width) Line)*>
                [~CloseFence(open.marker, open.width) | end]
                => Block::Code { language: open.language, contents: code_contents(contents, open.indent) },
            Heading => self,
            Lexeme<Line> => Block::Text(self),
        }

        Heading -> Block<'src> {
            ' '{0,3} marks:Lexeme<'#'{1,6}>
                contents:Lexeme<([' ' | '\t'] (!Eol ~<char>)*)?> [~Eol | end]
                => Block::Heading { level: marks.len(), contents: heading_contents(contents) },
        }

        OpenFence -> Fence<'src> {
            indent:Lexeme<' '{0,3}> marks:Lexeme<MarkerRun>
                info:Lexeme<(!Eol ~<char>)*> [~Eol | end]
                if context.fences && marks.len() >= 3 && (!marks.starts_with('`') || !info.contains('`'))
                => Fence {
                    marker: marks.chars().next().unwrap(),
                    width: marks.len(),
                    indent: indent.len(),
                    language: info.split_ascii_whitespace().next().unwrap_or_default(),
                },
        }

        CloseFence(marker: char, width: usize) -> () {
            ' '{0,3} marks:Lexeme<MarkerRun> [' ' | '\t']* [~Eol | end]
                if marks.len() >= width && marks.starts_with(marker) => (),
        }

        MarkerRun -> () { ['`'+ | '~'+] => (), }
        Eol -> () { '\r' '\n'? => (), '\n' => (), }
        Line -> () {
            (!Eol ~<char>)* Eol => (),
            (!Eol ~<char>)+ end => (),
        }
    }
}

fn main() -> Result<(), parse_it::Error> {
    let source = "Example\n```rust\nfn main() {}\n```\n";
    let blocks =
        grammar::Document::default().parse_with_context(source, &Options { fences: true })?;
    println!("{blocks:#?}");
    Ok(())
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "json.rs"]
mod json_fixture;

#[cfg(test)]
mod tests {
    use parse_it::ParseIt;

    use super::{grammar, json_fixture, Block, Cow, Options};

    #[test]
    fn fence_width_is_captured_from_the_opening_and_shorter_fences_are_content() {
        let source = "````rust\né\n```\n````\ntail";
        let parser = grammar::Document::default();
        let options = Options { fences: true };
        parser.check_with_context(source, &options).unwrap();
        assert_eq!(
            parser.parse_with_context(source, &options).unwrap(),
            [
                Block::Code {
                    language: "rust",
                    contents: Cow::Borrowed("é\n```\n")
                },
                Block::Text("tail"),
            ]
        );
        assert!(parser
            .parse_with_context(source, &Options { fences: false })
            .unwrap()
            .iter()
            .all(|block| matches!(block, Block::Text(_))));
    }

    #[test]
    fn open_fences_end_at_eof_and_content_handles_line_endings_and_indent() {
        let source = "  ~~~~rust\r\n\té\r  body";
        let parser = grammar::Document::default();
        let options = Options { fences: true };
        assert_eq!(
            parser.parse_with_context(source, &options).unwrap(),
            [Block::Code {
                language: "rust",
                contents: Cow::Owned("  é\nbody\n".to_owned()),
            }]
        );
        let tree = parser.parse_syntax_with_context(source, &options);
        assert!(tree.is_complete());
        assert!(tree.diagnostics().is_empty());
        assert_eq!(tree.source(), source);
    }

    #[test]
    fn headings_borrow_raw_inline_text_at_line_endings_and_eof() {
        let source = "  ##\talpha #  \r\n# beta#\r### \\##\n   #";
        let parser = grammar::Document::default();
        let options = Options { fences: true };
        let blocks = parser.parse_with_context(source, &options).unwrap();
        assert_eq!(
            blocks,
            [
                Block::Heading {
                    level: 2,
                    contents: "alpha"
                },
                Block::Heading {
                    level: 1,
                    contents: "beta#"
                },
                Block::Heading {
                    level: 3,
                    contents: "\\##"
                },
                Block::Heading {
                    level: 1,
                    contents: ""
                },
            ]
        );
        let tree = parser.parse_syntax_with_context(source, &options);
        assert!(tree.is_complete() && tree.diagnostics().is_empty());
        assert_eq!(tree.source(), source);
    }

    fn conformance_cases(mut verify: impl FnMut(&str, &str, &str, &str)) -> bool {
        use json_fixture::JsonValue;

        let Some(path) = std::env::var_os("PARSE_IT_COMMONMARK_SPEC") else {
            return false;
        };
        let corpus = std::fs::read_to_string(path).expect("read CommonMark conformance corpus");
        let JsonValue::Array(examples) = json_fixture::parser().parse(&corpus).unwrap() else {
            panic!("expected the CommonMark spec example array");
        };
        for example in examples {
            let JsonValue::Object(fields) = example else {
                panic!("expected a CommonMark spec example");
            };
            let get = |key: &str| &fields.iter().find(|(name, _)| name == key).unwrap().1;
            let (
                JsonValue::String(section),
                JsonValue::Number(number),
                JsonValue::String(source),
                JsonValue::String(html),
            ) = (get("section"), get("example"), get("markdown"), get("html"))
            else {
                panic!("expected a named CommonMark spec example with reference HTML");
            };
            verify(section, number, source, html);
        }
        true
    }

    #[test]
    fn published_commonmark_atx_headings() {
        let options = Options { fences: true };
        let parser = grammar::Document::default();
        let mut tested = 0;
        if conformance_cases(|section, number, source, html| {
            if section != "ATX headings" {
                return;
            }
            let blocks = parser.parse_with_context(source, &options).unwrap();
            let levels: Vec<_> = blocks
                .iter()
                .filter_map(|block| match block {
                    Block::Heading { level, .. } => Some(*level),
                    _ => None,
                })
                .collect();
            let expected: Vec<_> = html
                .lines()
                .filter_map(|line| {
                    let [digit, b'>', ..] = line.strip_prefix("<h")?.as_bytes() else {
                        return None;
                    };
                    (b'1'..=b'6')
                        .contains(digit)
                        .then(|| usize::from(digit - b'0'))
                })
                .collect();
            assert_eq!(levels, expected, "case {number} for {source:?}");
            parser.check_with_context(source, &options).unwrap();
            tested += 1;
        }) {
            assert_eq!(tested, 18);
            eprintln!("CommonMark passed {tested} ATX heading level cases");
        }
    }

    #[test]
    fn published_commonmark_fenced_blocks() {
        fn escape(text: &str) -> String {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }

        let options = Options { fences: true };
        let parser = grammar::Document::default();
        let mut tested = 0;
        if conformance_cases(|section, number, source, html| {
            if section != "Fenced code blocks" || number == "128" {
                // Example 128 is a fence in a block quote.
                return;
            }
            let blocks = parser.parse_with_context(source, &options).unwrap();
            parser.check_with_context(source, &options).unwrap();
            let tree = parser.parse_syntax_with_context(source, &options);
            assert!(
                tree.is_complete() && tree.diagnostics().is_empty(),
                "case {number}"
            );
            let fenced: Vec<_> = blocks
                .iter()
                .filter_map(|block| {
                    let Block::Code { language, contents } = block else {
                        return None;
                    };
                    let language = if language.is_empty() {
                        String::new()
                    } else {
                        format!(" class=\"language-{}\"", escape(language))
                    };
                    Some(format!(
                        "<pre><code{language}>{}</code></pre>",
                        escape(contents.as_ref())
                    ))
                })
                .collect();
            // Example 134 is an indented block, with no fenced block.
            let expected: Vec<_> = html
                .match_indices("<pre><code")
                .filter(|_| number != "134")
                .map(|(start, _)| {
                    let tail = &html[start..];
                    let close = "</code></pre>";
                    let end = tail.find(close).expect("reference code block closes") + close.len();
                    &tail[..end]
                })
                .collect();
            assert_eq!(fenced, expected, "case {number} for {source:?}");
            tested += 1;
        }) {
            assert_eq!(tested, 28);
            eprintln!("CommonMark passed {tested} top-level fenced-block cases");
        }
    }
}
