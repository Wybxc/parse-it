# Your first parser

In this chapter we will write a parser for a small list of decimal integers. You need a Rust toolchain, but no previous experience with parser generators.

By the end, you will be able to read a grammar rule, return a Rust value from a match, and tell the difference between matching part of an input and parsing the whole input.

## Create a project

Use Rust 1.87 or later. Create a normal Cargo project:

```sh
cargo new parse-it-demo
cd parse-it-demo
```

For this development edition of the book, add the following dependency to the existing `[dependencies]` section of `Cargo.toml`:

```toml
parse-it = { git = "https://github.com/Wybxc/parse-it.git", rev = "081eeffd5f1f7e7d6e2180b1a89102b7b26645c8" }
```

The hyphen in the package name becomes an underscore in Rust imports: `parse_it`. The pinned revision keeps the examples aligned with the documentation even as the development branch changes.

## Match one character

Replace `src/main.rs` with this complete program:

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Answer -> bool {
            'y' => true,
            'n' => false,
        }
    }
}

fn main() -> Result<(), parse_it::Error> {
    let parser = grammar::Answer::default();
    assert_eq!(parser.parse("y")?, true);
    assert_eq!(parser.parse("n")?, false);
    assert!(parser.parse("?").is_err());
    println!("yes or no parsed successfully");
    Ok(())
}
```

Run it with `cargo run`. The generated parser is an ordinary Rust type called `grammar::Answer`. Its `parse` method comes from the `ParseIt` trait, which is why that trait is in scope.

Let's read the definition from the outside in.

| Part | Meaning |
| --- | --- |
| `parse_it!` | Procedural macro that turns the grammar into Rust code |
| `#[parser] mod grammar` | Introduces a parser module |
| `type Lexer = parse_it::CharLexer;` | Read the input as individual Unicode characters |
| `pub Answer -> bool` | Public rule returning a Rust `bool` |
| `'y' => true` | Match the character `y`, then produce `true` |

A **rule** is a named parser. A **production** is one alternative in a rule: a matching expression followed by a Rust action. A **terminal** matches an elementary input item, such as `'y'`. The action on the right of `=>` is called a semantic action because it turns the match into a value meaningful to your program.

The grammar is not a Rust `match` expression, even though the arrow and braces look familiar. The generator executes each production against input rather than matching an already available Rust value.

## Match a sequence

Two terminals next to each other mean “match the first and then the second.” You could recognize a greeting with this rule (put it inside the same parser module):

```rust,ignore
pub Hello -> () {
    'h' 'i' => (),
}
```

`Hello` matches `hi`. It returns `()` because this example only cares about successful recognition, not a useful result.

What happens to `hi!`? The rule itself can recognize `hi`, but `parse` also requires that no input remain. It therefore reports an error. Use `parse_prefix` if you intentionally want the first part:

```rust,ignore
let prefix = grammar::Hello::default().parse_prefix("hi!")?;
assert_eq!(prefix.consumed.start, 0);
assert_eq!(prefix.consumed.end, 2);
```

This distinction helps catch a common bug: accidentally accepting a valid beginning followed by invalid text.

## Return the text that matched

Let's try a rule that recognizes a decimal digit. A bracketed choice `[A | B]` matches the first successful member. Prefixing it with `@` keeps the character value rather than dropping it as punctuation.

```rust,ignore
Digit -> char {
    @['0' | '1' | '2' | '3' | '4' | '5' |
      '6' | '7' | '8' | '9'] => self,
}
```

`self` means the captured value of the matching expression. It is not the `self` of a Rust method. Here its type is `char`.

Appending `+` to a rule matches one or more repetitions. `Digit+` produces a `Vec<char>`. We can collect the characters into a `String` and convert it to a number. The arrow `=>?` accepts a Rust `Result`, so an integer that is too large becomes a parse error instead of a panic.

## Put the pieces together

Replace your program with the following example. It recognizes a nonempty comma-separated list, with no spaces for now.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Numbers -> Vec<u64> {
            first:Number rest:(',' Number)* => {
                let mut numbers = vec![first];
                numbers.extend(rest);
                numbers
            },
        }

        Number -> u64 {
            digits:Digit+ =>? digits.into_iter().collect::<String>().parse::<u64>(),
        }

        Digit -> char {
            @['0' | '1' | '2' | '3' | '4' | '5' |
              '6' | '7' | '8' | '9'] => self,
        }
    }
}

fn main() -> Result<(), parse_it::Error> {
    let parser = grammar::Numbers::default();
    let numbers = parser.parse("12,3,405")?;
    assert_eq!(numbers, vec![12, 3, 405]);
    assert!(parser.parse("").is_err());
    assert!(parser.parse("12,").is_err());
    println!("{numbers:?}");
    Ok(())
}
```

The output is `[12, 3, 405]`. Read the first production as “one number, followed by zero or more occurrences of a comma and a number.” `first:` and `rest:` give names to those two results. The comma participates in recognition but does not appear in `rest`. That is why `rest` is a vector of integers rather than a vector of `(char, u64)` pairs.

The next chapter explains these capture rules in detail. Later we will replace the repeated list pattern with a reusable grammar template and use a lexer to handle whitespace automatically.

## Try changing the grammar

Try the inputs `7`, `7,8`, `7,`, and `7 8`. Predict the result before you run the parser. Why is the last one rejected? At present our lexer emits every character, including spaces, and the grammar never asks for one.

Next: [Combining expressions and capturing values](guide/captures.md).
