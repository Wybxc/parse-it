//! Lua 5.4 source grammar with a borrowing AST and an editor syntax tree.

#[path = "lua/ast.rs"]
pub mod ast;
#[path = "lua/lex.rs"]
mod lex;

use parse_it::{
    parse_it, parser::ParseEntry, Error, ParseIt, ParseReport, ParserState, Prefix, ResourceLimits,
    SyntaxTree,
};

parse_it! {
    #[parser]
    mod grammar {
        use super::{ast, lex};
        use lex::Token;
        type Lexer = lex::Lua;

        pub mod expression {
            use super::{ast, Token};
            use super::statement::FunctionBody;
            include!("examples/lua/expression.pit");
        }

        mod statement {
            use super::ast;
            use super::expression::{Expr, ExpressionList, Name, Prefix};
            include!("examples/lua/statement.pit");
        }

        use statement::Block;
        pub Chunk -> ast::Block<'src> { Block => self, }
    }
}

/// The complete Lua parser with a depth budget for its precedence layers.
#[derive(Clone, Copy, Default)]
pub struct LuaParser;

impl LuaParser {
    fn input(source: &str) -> ParserState<'_, lex::Lua> {
        ParserState::with_limits(
            source,
            ResourceLimits {
                max_rule_depth: 512,
                ..ResourceLimits::default()
            },
        )
    }
}

impl ParseIt for LuaParser {
    type Lexer = lex::Lua;
    type Output<'src> = ast::Block<'src>;

    fn parse_stream<'src>(
        &self,
        input: &mut ParserState<'src, Self::Lexer>,
    ) -> Result<Self::Output<'src>, Error> {
        grammar::Chunk::default().parse_stream(input)
    }

    fn parse<'src>(&self, source: &'src str) -> Result<Self::Output<'src>, Error> {
        ParseEntry::parse_complete_input(&grammar::Chunk::default(), &mut Self::input(source), ())
    }

    fn check(&self, source: &str) -> Result<(), Error> {
        ParseEntry::check_input(&grammar::Chunk::default(), &Self::input(source), ())
    }

    fn parse_prefix<'src>(&self, source: &'src str) -> Result<Prefix<Self::Output<'src>>, Error> {
        ParseEntry::parse_prefix_input(&grammar::Chunk::default(), &mut Self::input(source), ())
    }

    fn parse_recovering<'src>(&self, source: &'src str) -> ParseReport<Self::Output<'src>> {
        ParseEntry::recover_input(&grammar::Chunk::default(), &mut Self::input(source), || ())
    }

    fn parse_syntax<'src>(&self, source: &'src str) -> SyntaxTree<'src> {
        ParseEntry::syntax_input(&grammar::Chunk::default(), &Self::input(source), || ())
    }

    fn parse_syntax_once<'src>(&self, source: &'src str) -> SyntaxTree<'src> {
        ParseEntry::syntax_once_input(&grammar::Chunk::default(), &Self::input(source), ())
    }
}

pub fn parser() -> LuaParser {
    LuaParser
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = if let Some(file) = std::env::args_os().nth(1) {
        std::fs::read_to_string(file)?
    } else {
        "local message <const> = 'hello'\nreturn message .. ' world'".into()
    };
    let output = parser().parse(&source)?;
    println!("{output:#?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Command};

    use super::{ast, grammar, parser, ParseIt};

    #[test]
    fn precedence_and_prefix_expressions_shape_the_ast() {
        use ast::Expr::{Binary, Number, Unary};

        let expr = grammar::expression::Expr::default();
        assert_eq!(
            expr.parse("-2^3^4").unwrap(),
            Unary(
                "-",
                Box::new(Binary(
                    "^",
                    Box::new(Number("2")),
                    Box::new(Binary("^", Box::new(Number("3")), Box::new(Number("4")))),
                )),
            )
        );
        let program = parser().parse("f{}.field[2]:method 'abc'").unwrap();
        let [ast::Statement::Call(ast::Expr::Call {
            method: Some("method"),
            ..
        })] = program.statements.as_slice()
        else {
            panic!("{program:?}")
        };
    }

    #[test]
    fn lexical_literals_and_invalid_assignments_follow_lua() {
        let parser = parser();
        for valid in [
            "\u{feff}#!/usr/bin/lua\nlocal a <const> = 0x.8p+1\nreturn a",
            "return 'a\\z \n b\\x20\\255\\u{7fffffff}'",
            "--[=[ comment ]=]\nreturn [==[ \n ]=]\n ]==]",
            "for k, v in pairs({[1]=2, x=true; 4,}) do print(k, v) end",
            "::again:: repeat if quit then break end until ready; goto again",
            "function a.b:c(x, ...) local y <close> = x return self, ... end",
        ] {
            assert!(
                parser.parse(valid).is_ok(),
                "{valid:?}: {:?}",
                parser.parse(valid)
            );
            assert!(parser.check(valid).is_ok(), "{valid:?}");
        }
        for invalid in [
            "return 1..2",
            "return '\\xG0'",
            "return '\\256'",
            "return [==[ unfinished ]=]",
            "f() = 2",
            "(x) = 1",
            "return 2; print(3)",
            "local abc <unknown>",
            "return true false",
        ] {
            assert!(parser.parse(invalid).is_err(), "{invalid:?}");
            assert!(parser.check(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn incomplete_chunks_still_have_a_lossless_syntax_tree() {
        fn rebuild(node: &parse_it::GreenNode, source: &str, actual: &mut String) {
            for element in node.children() {
                match element {
                    parse_it::SyntaxElement::Node(child) => rebuild(child, source, actual),
                    parse_it::SyntaxElement::Token(token) => {
                        actual.push_str(&source[token.span.start..token.span.end])
                    }
                    parse_it::SyntaxElement::Error(_) => {}
                }
            }
        }
        let source = "local f = function(x) return { result = x, 未完成";
        let tree = parser().parse_syntax(source);
        assert!(!tree.diagnostics().is_empty());
        let mut actual = String::new();
        rebuild(tree.root(), source, &mut actual);
        assert_eq!(actual, source);

        let repaired = parser().parse_syntax("function f(x) return x");
        assert!(repaired.is_complete());
        assert!(!repaired.diagnostics().is_empty());
    }

    #[test]
    fn official_suite_parses_with_the_reference_compiler() {
        std::thread::Builder::new()
            .name("lua conformance".to_owned())
            .stack_size(16 * 1024 * 1024)
            .spawn(check_official_suite)
            .expect("start Lua conformance thread")
            .join()
            .unwrap();
    }

    fn check_official_suite() {
        let (Some(directory), Some(luac)) = (
            std::env::var_os("PARSE_IT_LUA_TEST_SUITE"),
            std::env::var_os("PARSE_IT_LUAC"),
        ) else {
            return;
        };
        let version = Command::new(&luac).arg("-v").output().expect("run luac -v");
        assert!(String::from_utf8_lossy(&version.stdout).contains("Lua 5.4."));
        let parser = parser();
        let paths = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path());
        let mut comparable = 0;
        let mut skipped = 0;
        let mut disagreements = Vec::new();
        for path in paths {
            if path.extension().and_then(|ext| ext.to_str()) != Some("lua") {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                skipped += 1;
                continue;
            };
            let reference = Command::new(&luac)
                .args(["-p", "--"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                reference.status.success(),
                "{}: {}",
                path.display(),
                String::from_utf8_lossy(&reference.stderr)
            );
            if let Err(error) = parser.parse(&source) {
                disagreements.push((
                    path.file_name().unwrap().to_owned(),
                    error.diagnostic().render(&source),
                ));
            } else if let Err(error) = parser.check(&source) {
                disagreements.push((
                    path.file_name().unwrap().to_owned(),
                    error.diagnostic().render(&source),
                ));
            }
            comparable += 1;
        }
        assert!(comparable >= 25, "{comparable} public Lua fixtures");
        disagreements.sort_by_key(|(path, _)| path.clone());
        assert!(disagreements.is_empty(), "{disagreements:#?}");
        eprintln!(
            "Lua 5.4 matched luac on {comparable} official UTF-8 chunks ({skipped} non-UTF-8)"
        );
    }

    fn reference_accepts(luac: &Path, source: &str) -> bool {
        use std::{io::Write, process::Stdio};
        let mut child = Command::new(luac)
            .args(["-p", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("reference Lua parser");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        child.wait().unwrap().success()
    }

    #[test]
    fn generated_specimen_chunks_agree_with_luac() {
        let Some(luac) = std::env::var_os("PARSE_IT_LUAC") else {
            return;
        };
        let luac = Path::new(&luac);
        let parser = parser();
        for exp in [
            "nil",
            "false",
            "0xfe1p-2",
            "1..2",
            "f(,)",
            "a .. b",
            "(3",
            "{[1]=2;x=3;}",
            "'\\256'",
            "f'{x}'",
            "[=[é]=]",
        ] {
            for pair in [
                ("local x = ", ""),
                ("return ", ""),
                ("if ", " then return 1 end"),
                ("while ", " do break end"),
                ("f(", ")"),
            ] {
                let source = format!("{}{exp}{}", pair.0, pair.1);
                let reference = reference_accepts(luac, &source);
                assert_eq!(parser.parse(&source).is_ok(), reference, "{source:?}");
                assert_eq!(parser.check(&source).is_ok(), reference, "{source:?}");
            }
        }
    }
}
