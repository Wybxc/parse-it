# Context, parameters, and state

So far a rule's behavior depended only on the remaining tokens. Some formats need more information. A length-prefixed field tells you how many items to read; a language version enables new syntax; a declaration may introduce a name that affects the next declaration.

These are different needs. Start with the simplest one that expresses the dependency. There is no need to introduce a mutable environment just to pass a number to a rule.

## Pass a value to a rule

The format `3:aaa` means a digit, a colon, and exactly that many `a` characters. The length is known only after matching the prefix. A fixed grammar such as `'a'+` cannot enforce the count by itself.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Array -> Vec<char> {
            n:Length ':' items:Elements(n) => items,
        }
        pub Elements(size: usize) -> Vec<char> { @'a'{size} => self, }
        Length -> usize {
            @<char> if self.is_ascii_digit() => self.to_digit(10).unwrap() as usize,
        }
    }
}
assert_eq!(grammar::Array::default().parse("3:aaa").unwrap(), vec!['a'; 3]);
assert!(grammar::Array::default().parse("3:aa").is_err());
assert_eq!(grammar::Elements::default().parse("aa", 2).unwrap(), vec!['a'; 2]);
```

A value parameter is an ordinary Rust value available while a rule runs. It can determine a repetition bound, a predicate, another rule argument, or the resulting value. Unlike a grammar template argument, it is not substituted at compile time.

Names from earlier matches are available in later call arguments. The ownership rules are Rust's: `Rule(value)` moves or copies, `Rule(&value)` borrows, and `Rule(value.clone())` explicitly clones. If an action still needs the original value, use a borrow or otherwise preserve it. Destructuring an early capture while keeping its whole value in `self` may still require `Copy`. Use one production for a rule that consumes a move-only argument; speculative alternatives can share borrowed arguments.

This rule borrows a captured `String` to check the following character, then returns the same string:

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        pub Field -> String {
            label:Label ':' ~Confirm(&label) => label,
        }
        Label -> String { @['a' | 'b'] => self.to_string(), }
        Confirm(label: &str) -> () {
            ch:<char> if label.starts_with(ch) => (),
        }
    }
}

let parser = grammar::Field::default();
assert_eq!(parser.parse("a:a").unwrap(), "a");
assert!(parser.check("a:b").is_err());
```

## Share read-only context

Suppose a language can optionally enable a syntax extension. Passing a boolean through every rule would be tedious. Define a grammar-level `Context` instead:

```rust
use parse_it::parse_it;

pub struct Options { pub allow_special: bool }

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        type Context = super::Options;
        pub Mode -> &'static str {
            'a' if context.allow_special => "special",
            'a' => "ordinary",
        }
    }
}
fn main() {
    let parser = grammar::Mode::default();
    assert_eq!(parser.parse_with_context("a", &Options { allow_special: true }).unwrap(), "special");
    assert_eq!(parser.parse_with_context("a", &Options { allow_special: false }).unwrap(), "ordinary");
}
```

Context is read-only for an invocation. `if` is a semantic predicate: if it returns false, the alternative does not match. Here that means the parser tries the second production when the extension is disabled.

Use Context for language options, feature flags, or other fixed input to a grammar. Use rule parameters for information that changes from one local call to another (such as the width of a Markdown code fence).

## Accumulate information with construction state

What if you want to collect a side table while building the result? Ordinary semantic actions may be tried in a branch that later fails. A write to an unrelated global vector is not automatically undone.

Parse It offers managed state with a transaction protocol. Here a branch records a letter before it knows whether the following punctuation matches:

```rust
use parse_it::{parse_it, TruncateState};

parse_it! {
    #[parser]
    mod grammar {
        type Lexer = parse_it::CharLexer;
        type State = parse_it::TruncateState<char>;
        pub Program -> char {
            ch:Record '!' => ch,
            ch:Record '?' => ch,
        }
        Record -> char {
            value:<char> if value.is_ascii_alphabetic() => {
                state.push(value);
                value
            },
        }
    }
}
let mut letters = TruncateState::default();
let parser = grammar::Program::default();
assert_eq!(parser.parse_with_state("a?", &mut letters).unwrap(), 'a');
assert_eq!(letters.as_slice(), &['a']);
assert!(parser.parse_with_state("b?extra", &mut letters).is_err());
assert_eq!(letters.as_slice(), &['a']);
```

The failed `!` alternative must not leave another `a` in the vector. The first complete call commits its selected effects; the second fails its end check and rolls back. `TruncateState` implements rollback by truncating appended values.

| State policy | Choose it when... |
| --- | --- |
| `SimpleState<T>` | Speculative changes may remain, e.g. unused interned strings |
| `CloneState<T>` | The state is small and inexpensive to clone |
| `TruncateState<T>` | You append to a collection and need to undo those appends |
| `JournalState<T>` | You can provide inverse operations for edits |
| `DeferredState<T>` | An effect should run only after the outermost commit |

The policies implement `TransactionalState`. A custom policy must preserve nested transactions; committing an inner branch must not prevent rollback of its enclosing branch. `SimpleState` deliberately does not undo changes, even on failure. Construction state belongs in ordinary construction and recovery actions, not in decisions about whether input is accepted.

## Use recognition state when matches depend on changes

C declarations provide a classic example. After `typedef int T;`, the name `T` can be used in a type position. Recognition of `T x;` depends on a previous declaration, not just on a fixed context.

In a grammar with the appropriate lexer and rules, the key idea is:

```rust,ignore
type RecognitionState = parse_it::CloneState<Vec<String>>;

Typedef -> Decl {
    "typedef" "int" name:Ident ';' => {
        recognition.push(name.to_owned());
        Decl::Typedef(name)
    },
}
TypeName -> &'src str {
    name:Ident if recognition.iter().any(|known| known == name) => name,
}
```

Recognition state has a snapshot identity and participates in transactions. It may affect later matches, unlike ordinary construction state. Use `parse_with_recognition(source, &mut names)` to pass it to the entry. `check_with_recognition` must perform the changes needed to recognize the later tokens, then roll them back according to the state policy. See the complete [C declaration example](https://github.com/Wybxc/parse-it/blob/parse-it-v0.4.0/parse-it/examples/c_declarations.rs).

## Which mechanism should I use?

Choose a value parameter for one local dependency; Context for fixed shared configuration; State for output construction; and RecognitionState only when a managed update changes later matching behavior. This keeps the grammar readable and gives the compiler more opportunities to omit construction work during `check` or to cache results safely.

A mutable environment disables automatic rule memoization. In that setting, left recursion must lower to a loop. Transaction policies apply to managed state. Keep unrelated Rust side effects outside speculative actions.

Next: [Reporting and recovering from errors](errors.md).
