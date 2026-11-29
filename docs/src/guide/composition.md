# Reusable and modular grammars

Most grammars contain the same structural patterns again and again: lists of arguments, lists of parameters, values inside parentheses, and statements followed by a terminator. We should be able to name these patterns once instead of copying the grammar for every use.

## Use the standard patterns first

Recall the number list from the first chapter. The following single rule has the same nonempty-list structure:

```rust,ignore
Numbers -> Vec<u64> {
    Separated1<Number, ','> => self,
}
```

`Separated1` takes two grammar expressions as arguments: the element and its separator. It returns the elements and discards the separators. That is a *grammar template*, analogous to a generic function that takes parsers instead of ordinary values.

| Pattern | Example | Result |
| --- | --- | --- |
| `Separated<Item, Sep>` | `Separated<Number, ','>` | Possibly empty list, no trailing separator |
| `Separated1<Item, Sep>` | `Separated1<Number, ','>` | Nonempty list |
| `SeparatedTrailing<Item, Sep>` | `SeparatedTrailing<Number, ','>` | List allowing a trailing separator |
| `Delimited<Open, P, Close>` | `Delimited<'(', Number, ')'>` | Inner value |
| `Terminated<P, End>` | `Terminated<Number, ';'>` | Inner value, then match the end |
| `ManyUntil<P, End>` | `ManyUntil<Number, '!'>` | Repeated items, consuming the end expression |

In all these examples, `Number` is a rule. A grammar argument may also be a composed expression. That lets you use a small reusable structure without declaring a new rule for every pair of parentheses.

## Define your own template

Suppose a language has many nonempty comma-separated collections. You could define this reusable structure:

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        CommaItems<Item> -> Vec<Item::Output> {
            head:Item tail:(',' Item)* => {
                let mut result = vec![head];
                result.extend(tail);
                result
            },
        }

        Letter -> char { @['a' | 'b'] => self, }
        pub Letters { CommaItems<Letter> => self, }
    }
}

assert_eq!(grammar::Letters::default().parse("a,b").unwrap(), vec!['a', 'b']);
```

`Item` is a grammar parameter. In a template's result type, `Item::Output` projects the materialized capture type of the supplied grammar expression. Here `Letter` supplies a `char`, so `CommaItems<Letter>` returns `Vec<char>`. `Letters` forwards that value as `self` and inherits its result type. The compiler instantiates the template before analyzing the resulting grammar.

A bare literal is silent when passed to any template. `Echo<'x'>` projects `()` if `Echo` returns `Item::Output`, while `Echo<@'x'>` projects `char`. A composite argument such as `(@'x' @'y')` contributes two slots to a sequence. Bind the parameter in the template to receive the tuple as one value.

If the output is more complicated, you can declare an explicit Rust type parameter:

```rust,ignore
SeparatedCustom<T; Item: T, Sep: _> -> Vec<T> {
    head:Item tail:(~Sep Item)* => {
        let mut result: Vec<T> = vec![head];
        result.extend(tail);
        result
    },
}
```

Here `T` is a Rust type parameter and `Item` and `Sep` are grammar parameters. `_` allows any separator capture shape; `~Sep` ensures it is discarded. Call `SeparatedCustom<Letter, ','>` to infer `T`, or `SeparatedCustom<char; Letter, ','>` to supply it explicitly.

The macro can infer many structural capture types but cannot infer the result of arbitrary Rust code or an arbitrary token pattern. Wrap such a pattern in a rule with an explicit output type when inference is insufficient.

Templates are expanded at compile time. Recursive calls to the same template instance can be valid; infinitely expanding template arguments are rejected. Value parameters, introduced in the next chapter, work at run time instead.

## Split a large grammar into files

A small grammar fits in one Rust module. For a language with expressions, statements, and declarations, separate files may be easier to maintain. A fragment contains DSL rules and, where appropriate, Rust items. Include it within the parser module:

```rust,ignore
#[parser]
mod grammar {
    type Lexer = super::lex::Tokens;
    include!("grammar/expressions.pit");
    include!("grammar/statements.pit");
    pub Program -> ProgramAst { Statement* => ProgramAst(self), }
}
```

The include paths are relative to the consuming crate root. The compiler analyzes included rules as part of the same grammar, and Cargo tracks the files. The current implementation cannot give every Rust type error inside a fragment a native source span; grammar-specific diagnostics can identify the fragment and declaration.

To give a file its own grammar namespace, declare a file module.

```rust,ignore
#[parser]
mod grammar {
    type Lexer = super::lex::Tokens;

    #[path = "grammar/expressions.pit"]
    pub mod expressions;
    use expressions::Expr;

    pub Program { Expr end => self, }
}
```

The fragment can have its own `use` declarations. A bare `mod expressions;`
at an inline parser root searches `src/expressions.pit` and
`src/expressions/mod.pit`. The [Lua example](validation.md#lua-54-source-syntax)
uses file modules for its mutually dependent expressions and statements.

## Give rules a namespace

A file split alone does not prevent two files from defining the same name. Grammar namespaces address that problem. Use nested `mod` blocks and `use` declarations inside the parser module.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub mod left {
            pub Value { Hidden => self, }
            Hidden { @'a' => self, }
        }
        mod right {
            pub Value { Hidden => self, }
            Hidden { @'b' => self, }
        }
        use left::Value as Left;
        use right::Value as Right;
        pub Pair -> (char, char) { Left Right => self, }
    }
}
fn main() {
    assert_eq!(grammar::Pair::default().parse("ab").unwrap(), ('a', 'b'));
    assert_eq!(grammar::left::Value::default().parse("a").unwrap(), 'a');
}
```

The two `Hidden` rules are private to their namespaces. The parser generator resolves rule imports, and rustc resolves Rust type and function imports in their lexical modules. `self::` and `super::` address the current and enclosing scope. Import grammar rules by name, with a group or `as` alias as needed. Put `pub` on the concrete rule and its containing module to expose a nested Rust entry. All resolved rules participate in the same recursion analysis.

A module can also use a grammar rule and a Rust type with the same name. The grammar position refers to the rule, while `-> Value` refers to the Rust type. A `use` path that could import both is ambiguous. See [name resolution](../reference/grammar.md#files-and-namespaces) for disambiguation.

These rules infer their outputs because each action forwards `self` and the capture type is known. Give rules with arbitrary actions, unknown captures, or recursive output inference an explicit result type.

## Call a handwritten parser

Sometimes a format requires an algorithm better expressed in Rust than in a grammar. Declare it as an external rule rather than forcing the grammar to express everything.

```rust
use parse_it::{parse_it, Failure, ParseInput, ParseIt};

fn pair(input: &mut ParseInput<'_>) -> Result<char, Failure> {
    input.parse_char('(')?;
    let ch = input.parse_char('a')?;
    input.parse_char(')')?;
    Ok(ch)
}

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        #[consumes_input]
        extern parser Pair -> char = super::pair;
        pub Wrapped -> char { Pair => self, '(' @'x' ')' => self, }
    }
}
fn main() {
    assert_eq!(grammar::Wrapped::default().parse("(x)").unwrap(), 'x');
}
```

The handwritten function works over the same input session. Its unsuccessful match is speculative, so an alternative can try from the original position. `#[consumes_input]` is a contract: a successful external rule must advance the token stream, and the runtime checks it. Do not use the annotation for a parser that may return successfully without consuming an event.

A compiled external rule can also delegate to a compatible parser in another crate. To specialize shared grammar source in the consuming crate, have an exported macro pass grammar tokens to a callback. The callback puts the rules in its grammar before `parse_it!` sees them.

```rust
use parse_it::{parse_it, ParseIt};

// A grammar library can export this macro from its crate root.
#[macro_export]
macro_rules! list_grammar {
    ($consumer:ident) => {
        $consumer! {
            pub CommaList<Item> -> Vec<Item::Output> {
                first:Item rest:(',' Item)* => {
                    let mut items = vec![first];
                    items.extend(rest);
                    items
                },
            }
        }
    };
}

macro_rules! language {
    ($($shared:tt)*) => {
        parse_it! {
            #[parser]
            mod grammar {
                type Lexer = parse_it::CharLexer;
                mod shared { $($shared)* }
                use shared::CommaList;
                Word { @['a' | 'b'] => self, }
                pub Words { CommaList<Word> => self, }
            }
        }
    };
}

list_grammar!(language);

fn main() {
    assert_eq!(grammar::Words::default().parse("a,b").unwrap(), ['a', 'b']);
}
```

A separate package can invoke `grammar_library::list_grammar!(language);` through its Cargo dependency. The template specializes to the consumer's `Word` rule, and the combined expansion participates in the same effect and recursion analysis. The predefined patterns additionally preserve silent capture shapes. The list primitives also use the runtime's recovery-aware progress handling. For example, `Separated1<&'a', ','>` reports no progress on `a` because its first item is a successful zero-width probe. In the template above, a standalone first match followed by repetition has no such first-item guard. Use the built-in list when progress and separator recovery are part of the contract.

Next: [Context, parameters, and state](context-state.md).
