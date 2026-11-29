//! A deliberately unoptimized model of Core Grammar over character tokens.

use crate::hash::HashMap;

use super::core::{literal_bound, Bounds, Construction, Grammar, Kind, Node, RuleId, Terminal};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Unit,
    Character(char),
    Text(String),
    Integer(usize),
    Tuple(Vec<Value>),
    Optional(Option<Box<Value>>),
    Repeated(Vec<Value>),
    Spanned(Box<Value>, usize, usize),
}

fn aggregate(values: Vec<Value>) -> Value {
    match values.len() {
        0 => Value::Unit,
        1 => values.into_iter().next().unwrap(),
        _ => Value::Tuple(values),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Mismatch,
    Committed(u32),
    Fatal,
}

#[derive(Clone, Copy, Default)]
struct Position {
    token: usize,
    owner: Option<u32>,
    cut: bool,
}

impl Position {
    fn resolve(self, failure: Failure) -> Failure {
        match (failure, self.owner, self.cut) {
            (Failure::Mismatch, Some(owner), true) => Failure::Committed(owner),
            _ => failure,
        }
    }
}

type ModelResult<T> = Result<T, Failure>;
type Seed = Option<(Value, usize)>;

struct Interpreter<'a> {
    grammar: &'a Grammar,
    input: &'a str,
    tokens: Vec<(usize, char)>,
    seeds: HashMap<(RuleId, usize), Seed>,
    fuel: usize,
}

impl<'a> Interpreter<'a> {
    fn prefix(grammar: &'a Grammar, name: &str, input: &'a str) -> ModelResult<(Value, usize)> {
        let id = grammar
            .rules
            .iter()
            .find(|rule| rule.display_name.value() == name)
            .unwrap()
            .id;
        let mut interpreter = Self {
            grammar,
            input,
            tokens: input.char_indices().collect(),
            seeds: HashMap::default(),
            fuel: 10_000,
        };
        let mut position = Position::default();
        let value = interpreter.rule(id, &mut position)?;
        Ok((value, interpreter.byte_at(position.token)))
    }

    fn byte_at(&self, position: usize) -> usize {
        self.tokens
            .get(position)
            .map_or(self.input.len(), |(start, _)| *start)
    }

    fn rule(&mut self, id: RuleId, position: &mut Position) -> ModelResult<Value> {
        let rule = &self.grammar.rules[id.0];
        let start = position.token;
        let key = (id, start);
        if let Some(seed) = self.seeds.get(&key) {
            let (value, end) = seed.clone().ok_or(Failure::Mismatch)?;
            position.token = end;
            return Ok(value);
        }

        assert!(
            rule.recursion_group
                .is_none_or(|(group, _)| self.grammar.recursion_groups[group].len() == 1),
            "use a direct recursive model entry"
        );
        if rule.left_recursive {
            self.seeds.insert(key, None);
        }

        loop {
            let mut fork = Position {
                token: start,
                ..Position::default()
            };
            let result = self.eval(&rule.body, &mut fork).map(aggregate);
            if !rule.left_recursive {
                let value = result?;
                position.token = fork.token;
                return Ok(value);
            }

            match result {
                Ok(value)
                    if self.seeds[&key]
                        .as_ref()
                        .is_none_or(|(_, end)| fork.token > *end) =>
                {
                    self.seeds.insert(key, Some((value, fork.token)));
                }
                Err(failure @ (Failure::Committed(_) | Failure::Fatal)) => {
                    self.seeds.remove(&key);
                    return Err(failure);
                }
                _ => break,
            }
        }

        let (value, end) = self.seeds.remove(&key).flatten().ok_or(Failure::Mismatch)?;
        position.token = end;
        Ok(value)
    }

    fn terminal(&self, terminal: &Terminal, position: &mut Position) -> ModelResult<Value> {
        let &(start, ch) = self.tokens.get(position.token).ok_or(Failure::Mismatch)?;
        let text = &self.input[start..start + ch.len_utf8()];
        let value = match terminal {
            Terminal::Character(expected) if expected.value() == ch => Value::Character(ch),
            Terminal::Literal(expected) if expected.value() == text => Value::Text(text.into()),
            Terminal::Character(_) | Terminal::Literal(_) => return Err(Failure::Mismatch),
            _ => panic!("opaque Rust terminals require an explicit model"),
        };
        position.token += 1;
        Ok(value)
    }

    fn eval(&mut self, node: &Node, position: &mut Position) -> ModelResult<Vec<Value>> {
        self.fuel = self.fuel.checked_sub(1).ok_or(Failure::Fatal)?;
        let capture = |value| {
            if node.captures.is_empty() {
                Vec::new()
            } else {
                vec![value]
            }
        };
        match &node.kind {
            Kind::Empty => Ok(Vec::new()),
            Kind::End if position.token == self.tokens.len() => Ok(Vec::new()),
            Kind::End => Err(Failure::Mismatch),
            Kind::Cut => {
                position.cut = true;
                Ok(Vec::new())
            }
            Kind::Terminal(terminal) | Kind::Expect { terminal, .. } => {
                Ok(capture(self.terminal(terminal, position)?))
            }
            Kind::Call(id, args) if args.is_empty() => Ok(capture(self.rule(*id, position)?)),
            Kind::Call(..) | Kind::External(_) => {
                panic!("opaque Rust calls require an explicit model")
            }
            Kind::Sequence(parts) => {
                let mut values = Vec::new();
                for part in parts {
                    values.extend(self.eval(part, position)?);
                }
                Ok(values)
            }
            Kind::Choice { id, branches } => {
                for branch in branches {
                    let mut fork = Position {
                        token: position.token,
                        owner: Some(*id),
                        cut: false,
                    };
                    match self
                        .eval(branch, &mut fork)
                        .map_err(|failure| fork.resolve(failure))
                    {
                        Ok(values) => {
                            position.token = fork.token;
                            return Ok(values);
                        }
                        Err(Failure::Mismatch) => {}
                        Err(failure) => return Err(failure),
                    }
                }
                Err(Failure::Mismatch)
            }
            Kind::Lookahead { body, positive } => {
                let mut probe = Position {
                    token: position.token,
                    ..Position::default()
                };
                match self.eval(body, &mut probe) {
                    Ok(_) if *positive => Ok(Vec::new()),
                    Err(Failure::Mismatch | Failure::Committed(_)) if !positive => Ok(Vec::new()),
                    Err(Failure::Fatal) => Err(Failure::Fatal),
                    _ => Err(Failure::Mismatch),
                }
            }
            Kind::Repeat { body, bounds } => {
                let (min, max) = match bounds {
                    Bounds::Optional => (0, Some(1)),
                    Bounds::Unbounded(min) => (*min, None),
                    Bounds::Bounded { min, max } => {
                        let min = literal_bound(min).expect("static model bound");
                        (
                            min,
                            Some(
                                max.as_deref()
                                    .map_or(min, |max| literal_bound(max).unwrap()),
                            ),
                        )
                    }
                };
                let mut values = Vec::new();
                while max.is_none_or(|limit| values.len() < limit) {
                    let start = position.token;
                    if let Some(value) = self.probe(body, position)? {
                        if position.token == start && max.is_none() {
                            return Err(Failure::Fatal);
                        }
                        values.push(value);
                    } else {
                        break;
                    }
                }
                if values.len() < min {
                    return Err(Failure::Mismatch);
                }
                if matches!(bounds, Bounds::Optional) {
                    Ok(capture(Value::Optional(values.pop().map(Box::new))))
                } else {
                    Ok(capture(Value::Repeated(values)))
                }
            }
            Kind::List {
                item,
                separator,
                required,
                trailing,
            } => Ok(capture(Value::Repeated(
                self.list(item, separator, *required, *trailing, position)?,
            ))),
            Kind::WithSpan { body, lexeme } => {
                let start = self.byte_at(position.token);
                let value = aggregate(self.eval(body, position)?);
                let end = self.byte_at(position.token);
                Ok(capture(if *lexeme {
                    Value::Text(self.input[start..end].into())
                } else {
                    Value::Spanned(Box::new(value), start, end)
                }))
            }
            Kind::Bind(body) => Ok(vec![aggregate(self.eval(body, position)?)]),
            Kind::Argument { body, .. } => self.eval(body, position),
            Kind::Erase(body) => {
                self.eval(body, position)?;
                Ok(Vec::new())
            }
            Kind::Construct(action) => {
                let values = self.eval(&action.body, position)?;
                Ok(vec![execute(action, values)?])
            }
        }
    }

    fn probe(&mut self, node: &Node, position: &mut Position) -> ModelResult<Option<Value>> {
        let mut fork = Position {
            cut: false,
            ..*position
        };
        match self
            .eval(node, &mut fork)
            .map_err(|failure| fork.resolve(failure))
        {
            Ok(values) => {
                position.token = fork.token;
                position.cut |= fork.cut;
                Ok(Some(aggregate(values)))
            }
            Err(Failure::Mismatch) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    fn list(
        &mut self,
        item: &Node,
        separator: &Node,
        required: bool,
        trailing: bool,
        position: &mut Position,
    ) -> ModelResult<Vec<Value>> {
        let start = position.token;
        let Some(first) = self.probe(item, position)? else {
            return if required {
                Err(Failure::Mismatch)
            } else {
                Ok(Vec::new())
            };
        };
        if position.token == start {
            return Err(Failure::Fatal);
        }
        let mut values = vec![first];
        loop {
            let mut fork = *position;
            if self.probe(separator, &mut fork)?.is_none() {
                break;
            }
            let item = self.probe(item, &mut fork)?;
            match item {
                Some(value) if fork.token != position.token => {
                    values.push(value);
                    *position = fork;
                }
                Some(_) => return Err(Failure::Fatal),
                None => {
                    if trailing {
                        *position = fork;
                    }
                    break;
                }
            }
        }
        Ok(values)
    }
}

fn execute(action: &Construction, values: Vec<Value>) -> ModelResult<Value> {
    if let Some(predicate) = &action.predicate {
        match &*predicate.expression {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Bool(value),
                ..
            }) if value.value => {}
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Bool(_),
                ..
            }) => return Err(Failure::Mismatch),
            _ => panic!("opaque predicates require an explicit model"),
        }
    }
    let value = aggregate(values);
    if action.uses_aggregate {
        return Ok(value);
    }
    if action.fallible {
        if let syn::Expr::Call(call) = &*action.action {
            if matches!(&*call.func, syn::Expr::Path(path) if path.path.segments.last().unwrap().ident == "Err")
            {
                return Err(Failure::Fatal);
            }
        }
    }
    match &*action.action {
        syn::Expr::Tuple(tuple) if tuple.elems.is_empty() => Ok(Value::Unit),
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(number),
            ..
        }) => Ok(Value::Integer(number.base10_parse().unwrap())),
        syn::Expr::Binary(syn::ExprBinary {
            op: syn::BinOp::Add(_),
            right,
            ..
        }) => {
            let (
                Value::Integer(lhs),
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Int(rhs),
                    ..
                }),
            ) = (value, &**right)
            else {
                panic!("model addition needs two integers");
            };
            Ok(Value::Integer(lhs + rhs.base10_parse::<usize>().unwrap()))
        }
        _ => panic!("opaque Rust actions require an explicit model"),
    }
}

mod tests {
    use parse_it::{ErrorKind, ParseIt, Spanned};

    use crate::syntax::{Mod, ParseIt as Program};

    use super::*;

    macro_rules! fixture {
        ($($grammar:tt)*) => {
            parse_it::parse_it! { $($grammar)* }

            fn grammar() -> Grammar {
                let Program { mut mods } = syn::parse_str(stringify!($($grammar)*)).unwrap();
                let Mod::Parser(parser) = mods.pop().unwrap() else { panic!("parser fixture"); };
                parser.compile().expect("valid fixture")
            }
        };
    }

    fixture! {
        #[parser]
        mod generated {
            type Lexer = parse_it::CharLexer;

            pub Items -> (Vec<char>, Option<parse_it::Spanned<char>>) {
                SeparatedTrailing<@['a' | 'b'], ','> Spanned<@'é'>? => self,
            }

            pub Nested -> (char, char) {
                &'a' (@'a' ~',') (!'!' @'b') => self,
            }

            pub Borrowed -> &'src str {
                Lexeme<'a' 'é'> => self,
            }

            pub Fixed -> Vec<char> {
                @'a'{1, 3} => self,
            }

            pub TestCut -> () {
                'a' ^ 'b' => (),
                'a' 'é' => (),
            }

            pub Guard -> () {
                'a' if false => (),
                'b' if true => (),
                'é' =>? Err::<(), _>("semantic failure"),
            }

            pub Sum -> usize {
                lhs:Sum '+' 'a' => lhs + 1,
                'a' => 1,
            }

            pub Seed -> usize {
                empty (value:Seed) '+' => value + 1,
                empty => 0,
            }
        }
    }

    fn check<'a, P: ParseIt>(
        grammar: &Grammar,
        name: &str,
        parser: &P,
        source: &'a str,
        into_model: impl FnOnce(P::Output<'a>) -> Value,
    ) {
        let modeled = Interpreter::prefix(grammar, name, source);
        match (modeled, parser.parse_prefix(source)) {
            (Ok((value, end)), Ok(prefix)) => {
                assert_eq!(prefix.consumed.end, end, "{name} on {source:?}");
                assert_eq!(into_model(prefix.output), value, "{name} on {source:?}");
                assert_eq!(
                    parser.check(source).is_ok(),
                    end == source.len(),
                    "{name} on {source:?}"
                );
            }
            (Err(failure), Err(error)) => {
                assert_eq!(
                    failure == Failure::Fatal,
                    error.kind() == ErrorKind::Semantic,
                    "{name} on {source:?}"
                );
                assert!(parser.check(source).is_err());
            }
            (expected, actual) => panic!(
                "{name} on {source:?}: model {expected:?}, generated success = {}",
                actual.is_ok()
            ),
        }
    }

    #[test]
    fn sampled_grammars_keep_flat_captures_after_grouping_and_silent_insertions() {
        use proc_macro2::{Span, TokenStream};
        use quote::quote;

        fn compile(body: TokenStream) -> Grammar {
            let Program { mut mods } = syn::parse2(quote! {
                #[parser]
                mod sampled {
                    type Lexer = parse_it::CharLexer;
                    pub Entry -> (char, char, char) { #body end => self, }
                }
            })
            .unwrap();
            let Mod::Parser(parser) = mods.pop().unwrap() else {
                panic!("parser fixture");
            };
            parser.compile().expect("valid grammar")
        }

        let alphabet = ['a', 'b', 'c', 'é', '日', '🙂'];
        let mut seed = 2718_u64;
        for _ in 0..128 {
            let values = std::array::from_fn::<_, 3, _>(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                alphabet[(seed >> 32) as usize % alphabet.len()]
            });
            let [a, b, c] = values.map(|ch| syn::LitChar::new(ch, Span::call_site()));
            let flat = compile(quote! { @#a @#b @#c });
            let nested = compile(quote! { @((#a #b) #c) });
            let silent = compile(quote! { @#a ~('!' '?') @#b @#c });
            let input: String = values.into_iter().collect();
            let noisy = format!("{}!?{}{}", values[0], values[1], values[2]);
            let expected = Value::Tuple(values.into_iter().map(Value::Character).collect());
            for (grammar, source) in [(flat, &input), (nested, &input), (silent, &noisy)] {
                assert_eq!(
                    Interpreter::prefix(&grammar, "Entry", source),
                    Ok((expected.clone(), source.len()))
                );
                assert!(grammar.expand().is_ok());
            }
        }
    }

    #[test]
    fn memoization_distinguishes_literal_and_opaque_value_arguments() {
        let Program { mut mods } = syn::parse2(quote::quote! {
            #[parser]
            mod memo {
                type Lexer = parse_it::CharLexer;

                fn argument() -> char { 'a' }

                pub Entry -> () {
                    Constant 'b' => (),
                    Constant 'c' => (),
                    Opaque 'd' => (),
                    Opaque 'e' => (),
                }
                Constant -> () { Leaf('a') => (), }
                Opaque -> () { Leaf(argument()) => (), }
                Leaf(_argument: char) -> () { 'a' => (), }
            }
        })
        .unwrap();
        let Mod::Parser(parser) = mods.pop().unwrap() else {
            panic!("expected a parser");
        };
        let grammar = parser.compile().unwrap();
        let policy = |name: &str| {
            grammar
                .rules
                .iter()
                .find(|rule| rule.display_name.value() == name)
                .unwrap()
                .memo
        };
        assert!(policy("Constant").emit_failures);
        assert!(policy("Constant").check_results);
        assert!(!policy("Opaque").emit_failures);
        assert!(!policy("Opaque").check_results);
    }

    #[test]
    fn interpreter_and_generated_rust_agree_on_short_inputs() {
        fn walk(prefix: &mut String, depth: usize, compare: &mut impl FnMut(&str)) {
            compare(prefix);
            if depth > 0 {
                for token in ['a', 'b', 'é', ',', '!', '+'] {
                    prefix.push(token);
                    walk(prefix, depth - 1, compare);
                    prefix.pop();
                }
            }
        }
        let grammar = grammar();
        let repeated =
            |items: Vec<char>| Value::Repeated(items.into_iter().map(Value::Character).collect());
        walk(&mut String::new(), 4, &mut |source| {
            check(
                &grammar,
                "Items",
                &generated::Items::default(),
                source,
                |(items, span)| {
                    let span = span.map(|Spanned { value, span }| {
                        Box::new(Value::Spanned(
                            Box::new(Value::Character(value)),
                            span.start,
                            span.end,
                        ))
                    });
                    Value::Tuple(vec![repeated(items), Value::Optional(span)])
                },
            );
            check(
                &grammar,
                "Nested",
                &generated::Nested::default(),
                source,
                |(left, right)| Value::Tuple(vec![Value::Character(left), Value::Character(right)]),
            );
            check(
                &grammar,
                "Borrowed",
                &generated::Borrowed::default(),
                source,
                |text| Value::Text(text.into()),
            );
            check(
                &grammar,
                "Fixed",
                &generated::Fixed::default(),
                source,
                repeated,
            );
            check(
                &grammar,
                "TestCut",
                &generated::TestCut::default(),
                source,
                |_| Value::Unit,
            );
            check(
                &grammar,
                "Guard",
                &generated::Guard::default(),
                source,
                |_| Value::Unit,
            );
            check(
                &grammar,
                "Sum",
                &generated::Sum::default(),
                source,
                Value::Integer,
            );
            check(
                &grammar,
                "Seed",
                &generated::Seed::default(),
                source,
                Value::Integer,
            );
        });
    }
}

mod sampled;
