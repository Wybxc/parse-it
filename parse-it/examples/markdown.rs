//! Markdown lines and backtick fences with a dynamic closing width.

use parse_it::parse_it;

pub struct Options {
    pub fences: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Block<'src> {
    Text(&'src str),
    Code {
        language: &'src str,
        contents: &'src str,
    },
}

parse_it! {
    #[parser]
    mod grammar {
        use super::{Block, Options};
        type Lexer = parse_it::CharLexer;
        type Context = Options;

        pub Document -> Vec<Block<'src>> { Block* => self, }

        Block -> Block<'src> {
            fence:OpenFence language:Lexeme<(!'\n' ~<char>)*> '\n'
                contents:Lexeme<(!CloseFence(fence.len()) Line)*> CloseFence(fence.len())
                => Block::Code { language, contents },
            Lexeme<Line> => Block::Text(self),
        }

        OpenFence -> &'src str {
            ticks:Lexeme<'`'+> if context.fences && ticks.len() >= 3 => ticks,
        }

        CloseFence(width: usize) -> () {
            ticks:Lexeme<'`'+> ' '* ['\n' | end] if ticks.len() >= width => (),
        }

        Line -> () {
            (!'\n' ~<char>)* '\n' => (),
            (!'\n' ~<char>)+ end => (),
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
mod tests {
    use super::*;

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
                    contents: "é\n```\n"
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
}
