//! An independent recognizer for sampled grammars. It never evaluates Core
//! nodes or uses the parsing runtime. The same samples are compiled as Rust.

use std::{env, fmt::Write, fs, path::PathBuf, process::Command};

#[derive(Clone, Debug)]
enum Expr {
    Empty,
    End,
    Token(char),
    Cut,
    Seq(Vec<Self>),
    Alt(Vec<Self>),
    Probe(Box<Self>, bool),
    Repeat(Box<Self>, usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reject {
    Mismatch,
    Committed,
}

#[derive(Clone, Copy)]
struct Cursor {
    offset: usize,
    cut: bool,
}

impl Cursor {
    fn reject(self) -> Reject {
        if self.cut {
            Reject::Committed
        } else {
            Reject::Mismatch
        }
    }
}

impl Expr {
    fn at(&self, input: &str, mut cursor: Cursor) -> Result<Cursor, Reject> {
        match self {
            Self::Empty => {}
            Self::End if cursor.offset == input.len() => {}
            Self::End => return Err(cursor.reject()),
            Self::Token(expected) => {
                let ch = input[cursor.offset..].chars().next();
                if ch != Some(*expected) {
                    return Err(cursor.reject());
                }
                cursor.offset += expected.len_utf8();
            }
            Self::Cut => cursor.cut = true,
            Self::Seq(parts) => {
                for part in parts {
                    cursor = part.at(input, cursor)?;
                }
            }
            Self::Alt(branches) => {
                for branch in branches {
                    let start = Cursor {
                        cut: false,
                        ..cursor
                    };
                    match branch.at(input, start) {
                        Ok(next) => {
                            return Ok(Cursor {
                                offset: next.offset,
                                ..cursor
                            })
                        }
                        Err(Reject::Mismatch) => {}
                        Err(Reject::Committed) => return Err(Reject::Committed),
                    }
                }
                return Err(cursor.reject());
            }
            Self::Probe(body, positive) => {
                let probe = body.at(
                    input,
                    Cursor {
                        cut: false,
                        ..cursor
                    },
                );
                if probe.is_ok() != *positive {
                    return Err(cursor.reject());
                }
            }
            Self::Repeat(body, min, max) => {
                for count in 0..*max {
                    let start = Cursor {
                        cut: false,
                        ..cursor
                    };
                    match body.at(input, start) {
                        Ok(next) => {
                            cursor.offset = next.offset;
                            cursor.cut |= next.cut;
                        }
                        Err(Reject::Mismatch) if count >= *min => break,
                        Err(Reject::Mismatch) => return Err(cursor.reject()),
                        Err(Reject::Committed) => return Err(Reject::Committed),
                    }
                }
            }
        }
        Ok(cursor)
    }

    fn prefix(&self, input: &str) -> Option<usize> {
        self.at(
            input,
            Cursor {
                offset: 0,
                cut: false,
            },
        )
        .ok()
        .map(|result| result.offset)
    }

    fn dsl(&self) -> String {
        match self {
            Self::Empty => "empty".into(),
            Self::End => "end".into(),
            Self::Token(ch) => format!("{ch:?}"),
            Self::Cut => "^".into(),
            Self::Seq(parts) => format!(
                "({})",
                parts.iter().map(Self::dsl).collect::<Vec<_>>().join(" ")
            ),
            Self::Alt(parts) => format!(
                "[{}]",
                parts.iter().map(Self::dsl).collect::<Vec<_>>().join(" | ")
            ),
            Self::Probe(body, true) => format!("&({})", body.dsl()),
            Self::Probe(body, false) => format!("!({})", body.dsl()),
            Self::Repeat(body, min, max) => format!("({}){{{min},{max}}}", body.dsl()),
        }
    }
}

struct Random(u64);

impl Random {
    fn choose(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) as usize % count
    }

    fn expression(&mut self, depth: usize, cuts: bool) -> Expr {
        let tag = self.choose(if depth > 0 {
            11
        } else if cuts {
            5
        } else {
            4
        });
        match tag {
            0 => Expr::Empty,
            1 => Expr::End,
            2 => Expr::Token('a'),
            3 => Expr::Token('é'),
            4 if cuts => Expr::Cut,
            4 => Expr::Token('b'),
            5 => Expr::Seq(vec![
                self.expression(depth - 1, cuts),
                self.expression(depth - 1, cuts),
            ]),
            6 => Expr::Alt(vec![
                self.expression(depth - 1, cuts),
                self.expression(depth - 1, cuts),
            ]),
            7 => Expr::Probe(Box::new(self.expression(depth - 1, cuts)), true),
            8 => Expr::Probe(Box::new(self.expression(depth - 1, cuts)), false),
            9 => Expr::Repeat(Box::new(self.expression(depth - 1, cuts)), 0, 2),
            _ => Expr::Repeat(Box::new(self.expression(depth - 1, cuts)), 1, 3),
        }
    }
}

fn inputs() -> Vec<String> {
    fn extend(inputs: &mut Vec<String>, prefix: &str, remaining: usize) {
        inputs.push(prefix.to_owned());
        if remaining > 0 {
            for ch in ['a', 'b', 'é'] {
                let mut longer = prefix.to_owned();
                longer.push(ch);
                extend(inputs, &longer, remaining - 1);
            }
        }
    }
    let mut corpus = Vec::new();
    extend(&mut corpus, "", 4);
    corpus
}

#[test]
fn recognition_laws_have_executable_side_conditions() {
    let mut random = Random(8172);
    let inputs = inputs();
    for _ in 0..128 {
        let p = random.expression(2, false);
        let q = random.expression(2, false);
        let r = random.expression(2, false);
        let left = Expr::Seq(vec![p.clone(), Expr::Alt(vec![q.clone(), r.clone()])]);
        let right = Expr::Alt(vec![
            Expr::Seq(vec![p.clone(), q.clone()]),
            Expr::Seq(vec![p.clone(), r.clone()]),
        ]);
        let grouped = Expr::Seq(vec![Expr::Seq(vec![p.clone(), q.clone()]), r.clone()]);
        let flat = Expr::Seq(vec![p, q, r]);
        for text in &inputs {
            assert_eq!(left.prefix(text), right.prefix(text));
            assert_eq!(grouped.prefix(text), flat.prefix(text));
        }
    }

    let a = Expr::Token('a');
    let ab = Expr::Seq(vec![Expr::Token('a'), Expr::Token('b')]);
    let end = Expr::End;
    let left = Expr::Seq(vec![Expr::Alt(vec![a.clone(), ab.clone()]), end.clone()]);
    let right = Expr::Alt(vec![
        Expr::Seq(vec![a, end.clone()]),
        Expr::Seq(vec![ab, end]),
    ]);
    assert_eq!(left.prefix("ab"), None);
    assert_eq!(right.prefix("ab"), Some(2));

    let committed = Expr::Seq(vec![Expr::Token('a'), Expr::Cut, Expr::Token('b')]);
    let fallback = Expr::Token('a');
    let scoped = Expr::Alt(vec![
        Expr::Seq(vec![committed.clone(), Expr::End]),
        fallback.clone(),
    ]);
    let nested = Expr::Alt(vec![Expr::Probe(Box::new(committed), true), fallback]);
    assert_eq!(scoped.prefix("a"), None);
    assert_eq!(nested.prefix("a"), Some(1));
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn compile_sampled_grammars_and_compare_four_observations() {
    let seed = env::var("PARSE_IT_GRAMMAR_SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or(0x87ad_2b69);
    let mut random = Random(seed);
    let mut grammars = Vec::new();
    let mut sources = String::new();
    for index in 0..24 {
        let mut expression = random.expression(3, true);
        if index % 3 == 0 {
            // These grammars admit sound direct token dispatch.
            expression = Expr::Alt(vec![
                Expr::Seq(vec![Expr::Token('a'), expression]),
                Expr::Seq(vec![Expr::Token('b'), random.expression(2, true)]),
            ]);
        }
        let dsl = expression.dsl();
        writeln!(
            sources,
            "pub Sample{index} -> usize {{ value:Spanned<{dsl}> => value.span.end - value.span.start, }}"
        )
        .unwrap();
        grammars.push(expression);
    }

    let inputs = inputs();
    let quotes = inputs
        .iter()
        .map(|text| format!("{text:?}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut program =
        format!("use parse_it::{{ParseIt, parse_it}};\nconst INPUTS: &[&str] = &[{quotes}];\n");
    for (module, optimize, defer) in [
        ("plain", false, false),
        ("optimized", true, false),
        ("deferred", true, true),
    ] {
        writeln!(program, "parse_it! {{ #[parser] #[parse_it(optimize = {optimize}, defer_actions = {defer}, lints = \"allow\")] mod {module} {{ type Lexer = parse_it::CharLexer; {sources} }} }}").unwrap();
    }
    let mut lhs = String::new();
    let mut rhs = String::new();
    for index in 0..9 {
        // Pure, terminating subexpressions. A moved choice must never own a cut.
        let p = random.expression(2, false).dsl();
        let q = random.expression(2, false).dsl();
        let r = random.expression(2, false).dsl();
        for (sources, grouped, choice, erase, ty) in [
            (
                &mut lhs,
                format!("(({p} {q}) {r})"),
                format!("({p} [{q} | {r}])"),
                format!("~({p} @'a')"),
                "",
            ),
            (
                &mut rhs,
                format!("({p} ({q} {r}))"),
                format!("[({p} {q}) | ({p} {r})]"),
                format!("~(~({p} @'a'))"),
                "-> ::parse_it::Spanned<()>",
            ),
        ] {
            writeln!(
                sources,
                "pub Group{index} {{ Spanned<{grouped}> => self, }}"
            )
            .unwrap();
            writeln!(
                sources,
                "pub Erase{index} {ty} {{ Spanned<{erase}> => self, }}"
            )
            .unwrap();
            writeln!(
                sources,
                "pub Choice{index} {{ Spanned<{choice}> => self, }}"
            )
            .unwrap();
        }
    }
    for (module, rules) in [("original", lhs), ("rewritten", rhs)] {
        writeln!(program, "parse_it! {{ #[parser] #[parse_it(lints = \"allow\")] mod {module} {{ type Lexer = parse_it::CharLexer; {rules} }} }}").unwrap();
    }
    program.push_str(
        r#"
        macro_rules! library_client {
            ($($shared:tt)*) => {
                parse_it! {
                    #[parser]
                    mod consuming_crate {
                        type Lexer = parse_it::CharLexer;
                        mod shared { $($shared)* }
                        use shared::Pair;
                        fn count() -> usize { 2 }
                        pub Entry { Pair<@'a'{count()}> => self, }
                    }
                }
            }
        }
        grammar_library::pair_template!(library_client);
    "#,
    );
    program.push_str(include_str!("verify_sampled.in"));
    program.push_str("fn main() {\n");
    for (index, expression) in grammars.iter().enumerate() {
        let expected = inputs
            .iter()
            .map(|text| format!("{:?}", expression.prefix(text)))
            .collect::<Vec<_>>()
            .join(",");
        writeln!(program, "verify({index}, &plain::Sample{index}::default(), &optimized::Sample{index}::default(), &deferred::Sample{index}::default(), &[{expected}]);").unwrap();
    }
    for index in 0..9 {
        for (law, rule, tree) in [
            ("sequence associativity", "Group", true),
            ("erasure and type annotation", "Erase", true),
            ("left distribution", "Choice", false),
        ] {
            writeln!(program, "verify_rewrite({law:?}, &original::{rule}{index}::default(), &rewritten::{rule}{index}::default(), {tree});").unwrap();
        }
    }
    program.push_str(
        r#"
        assert_eq!(consuming_crate::Entry::default().parse("aa!").unwrap(), (vec!['a', 'a'], '!'));
        assert!(consuming_crate::Entry::default().check("a!").is_err());
    "#,
    );
    program.push_str("}\n");

    let path = env::temp_dir().join(format!("parse-it-sampled-{}", std::process::id()));
    fs::create_dir(&path).expect("create a private scratch directory for generated grammars");
    let scratch = Scratch(path);
    fs::create_dir(scratch.0.join("src")).unwrap();
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../parse-it")
        .canonicalize()
        .unwrap();
    fs::write(scratch.0.join("Cargo.toml"), format!(
        "[package]\nname = \"parse-it-sampled\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[dependencies]\nparse-it = {{ path = {:?} }}\ngrammar-library = {{ path = \"library\" }}\n[workspace]\n",
        runtime,
    )).unwrap();
    fs::create_dir_all(scratch.0.join("library/src")).unwrap();
    fs::write(
        scratch.0.join("library/Cargo.toml"),
        "[package]\nname = \"grammar-library\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        scratch.0.join("library/src/lib.rs"),
        r#"
        #[macro_export]
        macro_rules! pair_template {
            ($client:ident) => {
                $client! { pub Pair<Item> -> (Item::Output, char) { Item @'!' => self, } }
            }
        }
    "#,
    )
    .unwrap();
    fs::copy(runtime.join("../Cargo.lock"), scratch.0.join("Cargo.lock")).unwrap();
    fs::write(scratch.0.join("src/main.rs"), program).unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["run", "--quiet", "--offline", "--manifest-path"])
        .arg(scratch.0.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", scratch.0.join("target"))
        .output()
        .expect("compile and evaluate generated grammars");
    assert!(
        result.status.success(),
        "grammar seed {seed}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
}

macro_rules! mutual {
    ($module:ident, $optimize:literal) => {
        parse_it::parse_it! {
            #[parser]
            #[parse_it(optimize = $optimize)]
            mod $module {
                type Lexer = parse_it::CharLexer;
                pub A -> usize { value:B 'a' => value + 1, 'x' => 1, empty => 0, }
                pub B -> usize { value:A 'b' => value + 1, 'y' => 1, }
            }
        }
    };
}

mutual!(plain_mutual, false);
mutual!(optimized_mutual, true);

#[test]
fn mutual_growth_agrees_with_reachability_over_unrolled_derivations() {
    use parse_it::ParseIt;
    use std::collections::VecDeque;

    let mut sources = vec![String::new()];
    let mut layer = vec![String::new()];
    for _ in 0..5 {
        layer = layer
            .iter()
            .flat_map(|prefix| {
                ['a', 'b', 'x', 'y']
                    .into_iter()
                    .map(move |ch| format!("{prefix}{ch}"))
            })
            .collect();
        sources.extend(layer.iter().cloned());
    }
    for source in &sources {
        let bytes = source.as_bytes();
        let mut queue = VecDeque::from([(0, 0)]);
        if bytes.first() == Some(&b'x') {
            queue.push_back((0, 1));
        }
        if bytes.first() == Some(&b'y') {
            queue.push_back((1, 1));
        }
        let mut greatest = [None, None];
        while let Some((rule, end)) = queue.pop_front() {
            if greatest[rule].is_none_or(|before| end > before) {
                greatest[rule] = Some(end);
            }
            let terminal = b"ba"[rule];
            if bytes.get(end) == Some(&terminal) {
                queue.push_back((1 - rule, end + 1));
            }
        }

        let a = optimized_mutual::A::default();
        let b = optimized_mutual::B::default();
        let left = a.parse_prefix(source);
        let right = b.parse_prefix(source);
        assert_eq!(left, plain_mutual::A::default().parse_prefix(source));
        assert_eq!(right, plain_mutual::B::default().parse_prefix(source));
        assert_eq!(
            left.map(|prefix| prefix.output).ok(),
            greatest[0],
            "A at {source:?}"
        );
        assert_eq!(
            right.map(|prefix| prefix.output).ok(),
            greatest[1],
            "B at {source:?}"
        );
        assert_eq!(a.check(source).is_ok(), greatest[0] == Some(source.len()));
        assert_eq!(b.check(source).is_ok(), greatest[1] == Some(source.len()));
    }
}
