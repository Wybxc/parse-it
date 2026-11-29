# Recursive grammars and expression trees

Lists can be described by repetition. Expressions, nested blocks, and parentheses require a different idea: a rule can refer to another rule, including itself.

## What should an expression return?

For a calculator, we might return a number immediately. A compiler often wants to preserve the expression's structure instead. An **abstract syntax tree** (AST) is a Rust data structure that describes the parts of a program that matter to later processing.

Here is a small expression grammar and AST. Its lexer recognizes numbers, whitespace, and punctuation. The AST deliberately does not implement `Clone`.

```rust
use parse_it::{parse_it, ParseIt};

#[derive(Debug, PartialEq, Eq)]
pub enum Expr {
    Number(u64),
    Add(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

parse_it! {
    #[lexer]
    mod lex {
        pub enum Token<'src> { Number(&'src str), Punct }
        pub Tokens -> Token<'src> {
            r"\s+" => continue,
            r"[0-9]+" => Token::Number(self),
            r"[+*()]" => Token::Punct,
        }
    }
    #[parser]
    mod grammar {
        use super::{Expr, lex::Token};
        type Lexer = super::lex::Tokens;

        pub Expression -> Expr {
            lhs:Expression '+' rhs:Term => Expr::Add(Box::new(lhs), Box::new(rhs)),
            Term => self,
        }
        Term -> Expr {
            lhs:Term '*' rhs:Atom => Expr::Mul(Box::new(lhs), Box::new(rhs)),
            Atom => self,
        }
        Atom -> Expr {
            '(' Expression ')' => self,
            Token::Number(text) =>? text.parse::<u64>().map(Expr::Number),
        }
    }
}

fn main() {
    let tree = grammar::Expression::default().parse("1 + 2 * 3").unwrap();
    assert_eq!(tree, Expr::Add(Box::new(Expr::Number(1)),
        Box::new(Expr::Mul(Box::new(Expr::Number(2)), Box::new(Expr::Number(3))))));
}
```

The output represents `1 + (2 * 3)`, not `(1 + 2) * 3`. We do not need a separate operator precedence table: the structure of the grammar already expresses the precedence.

## Recursive calls and precedence

`Atom` handles an individual number or a parenthesized expression. `Term` combines atoms with multiplication. `Expression` combines terms with addition. The hierarchy makes multiplication bind more tightly than addition. Parentheses return the enclosed expression, so they override the usual precedence.

```text
        Add
       /   \
      1    Mul
          /   \
         2     3
```

The first production of `Expression` starts with `Expression` itself. This is **direct left recursion**. A naive recursive-descent parser would keep calling itself without consuming a token. Parse It recognizes supported forms of left recursion and uses an appropriate execution strategy. For ordinary left-associative chains such as this, it can generate a loop.

The first production comes before the base case `Term`. If the base case comes first, ordered choice can make the recursive alternative unreachable. A productive base case is necessary so that the recursion can start.

## Associativity is also part of the grammar

Left recursion in this expression style makes `1 + 2 + 3` into `Add(Add(1, 2), 3)`. A right-recursive grammar would put the inner tree on the right. For subtraction, associativity can change the numeric result, not just the tree's shape.

If a grammar mixes left and right recursion in the same rule, the result can be less obvious. Prefer separate precedence rules and explicit associativity. General left recursion, including mutual recursion, uses bounded seed growth. Eager seed growth requires cloneable outputs. The loop-lowered expression form above can move its accumulator directly.

## Defer construction in mutually recursive rules

For eligible mutually recursive rules, `#[parse_it(defer_actions = "auto")]` lets seed growth store how to construct an owned output. Use either deferral setting when actions used only to construct the output can be delayed until a match is selected. Once parsing selects the final derivation, it runs the actions needed for that output. Here `Count` owns a value and deliberately omits `Clone`.

```rust
use parse_it::{parse_it, ParseIt};

pub struct Count(usize);

parse_it! {
    #[parser]
    #[parse_it(defer_actions = "auto")]
    mod grammar {
        use super::Count;
        type Lexer = parse_it::CharLexer;

        pub A -> Count {
            left:B 'a' => Count(left.0 + 1),
            'x' => Count(1),
        }
        B -> Count {
            left:A 'b' => Count(left.0 + 1),
            'y' => Count(1),
        }
    }
}

fn main() {
    let parser = grammar::A::default();
    assert!(parser.check("xbaba").is_ok());
    assert_eq!(parser.parse("xbaba").unwrap().0, 5);
}
```

Keep these actions free of observable side effects so their timing can change safely. The compiler selects eligible rules and their dependencies together. See the [left recursion reference](../reference/grammar.md#left-recursion) for the supported fragment.

## Build an AST or just recognize the input

You can use `check` if you only want to know whether the input is valid. The generated parser can skip actions that only construct an AST. It still runs actions that affect recognition, such as the fallible number conversion in the example.

```rust,ignore
let parser = grammar::Expression::default();
assert!(parser.check("1 + 2 * 3").is_ok());
assert!(parser.check("1 +").is_err());
```

Keep ordinary construction actions free of observable effects. They may be omitted in recognition mode or run during a speculative parse. Later chapters explain how to manage state explicitly.

Next: [Reusable and modular grammars](composition.md).
