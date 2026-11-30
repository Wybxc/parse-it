# From characters to tokens

The first parser used `CharLexer`: each Unicode scalar value is an input item. This is convenient for short formats, but a programming language usually deals with words, numbers, and punctuation rather than individual characters.

A **lexer** (also called a tokenizer or scanner) reads source text and produces tokens. A **parser** consumes those tokens and recognizes their grammatical relationships. The two roles are different: `42` is a number token; `42 + 5` is an expression made of several tokens.

## Make a tokenizing lexer

Let's revisit the number list. We want `12, 3, 405` to work without putting whitespace in every rule. This complete example introduces a lexer module alongside the parser module.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[lexer]
    mod lex {
        pub enum Token<'src> {
            Number(&'src str),
            Comma,
        }

        pub Tokens -> Token<'src> {
            r"[ \t\n\r]+" => continue,
            r"[0-9]+" => Token::Number(self),
            "," => Token::Comma,
        }
    }

    #[parser]
    mod grammar {
        use super::lex::Token;
        type Lexer = super::lex::Tokens;

        pub Numbers -> Vec<u64> {
            Separated1<Number, ','> => self,
        }

        Number -> u64 {
            Token::Number(text) =>? text.parse::<u64>(),
        }
    }
}

fn main() {
    let values = grammar::Numbers::default().parse("12, 3, 405").unwrap();
    assert_eq!(values, vec![12, 3, 405]);
}
```

A `#[lexer]` rule associates a regular expression with a Rust action. `self` on the right of a lexer rule is the matched source slice. `continue` means “skip this match and scan the next token.” Whitespace therefore disappears from the parser's token stream, though it remains in the original source.

`Token::Number(text)` is a Rust pattern used as a parser terminal. The variable `text` is captured and used by the fallible action. The comma terminal compares a token's source lexeme with `,`. You can also match the token variant when that is more useful.

`Separated1` is a standard reusable grammar for a nonempty separated list. We'll develop that idea in [Reusable and modular grammars](composition.md).

## Longest match and keyword priority

Imagine these lexer rules:

```rust,ignore
"if" => Token::If,
r"[a-zA-Z_][a-zA-Z_0-9]*" => Token::Ident(self),
```

On `ifdef`, the identifier rule can match all five characters; the keyword rule can only match two. The lexer selects the longer match. On `if`, both have length two, so the first declared rule wins.

Longest match is the default. Lexer patterns are regular expressions even when written as ordinary quoted Rust strings. Escape regex metacharacters such as `+` (`r"\+"`) and `.` (`r"\."`). A parser literal such as `"if"`, on the other hand, matches a **whole token lexeme** exactly; it is not a regex. With `CharLexer`, a multi-character keyword is not one token. Use `'i' 'f'` or introduce a lexer that emits the whole word.

## Choose a matcher backend

The default builds a bounded dense DFA on the first use of a lexer rule set in each thread and falls back to Thompson NFA when needed. To move DFA construction into macro expansion, put `#[parse_it(lexer_backend = "embedded")]` on the `#[lexer]` module. This can reduce first-use time for a rule set that fits in the embedded image. Use `"nfa"` to compare the Thompson backend under the same longest-match rules. All three preserve token selection and tie order. See [lexer configuration](../reference/lexer.md#selection-versus-implementation) for fallback and ordered-match behavior.

## Inspect tokens directly

`LexIt` is the lexer interface. Instead of building a parser you can inspect the token stream, including failures:

```rust,ignore
use parse_it::{LexIt, LexerState};

let mut lexer = lex::Tokens::new();
let mut input = LexerState::new("12, 3");
while let Some(token) = lexer.try_next(&mut input)? {
    println!("{:?}", input.span());
    // Inspect `token` here.
}
```

`Ok(None)` means end of stream. `Err(LexError)` means the lexer encountered invalid input; do not confuse these. `next` is a convenience that discards the error, so prefer `try_next` when validating source.

A byte span describes the complete token even if it is made by a nested lexer. With UTF-8 a character can occupy several bytes, so do not interpret byte offsets as character counts.

## Borrow text instead of copying it

The token enum above contains `&'src str`. The `'src` lifetime is tied to the input string. The parser can return borrowing values too:

```rust,ignore
RawNumber -> &'src str {
    Token::Number(text) => text,
}
```

This is often useful for identifiers and raw literals. The original string must outlive the result. There is no need to use a lifetime on a rule whose output owns its data. For escaped strings, `Cow<'src, str>` is often a practical value type: borrow when no decoding is required and allocate when it is.

## More complex lexers

A lexer rule can include another named lexer or call a sublexer through `lex!(Rule)` or `lex_one!(Rule)`. This is useful for a quoted string, where the rules inside the quotes differ from those outside. A handwritten lexer can implement `LexIt` directly, maintain a mode stack, or emit virtual tokens for indentation. The parser buffers its input events so a speculative alternative does not run the lexer again for the same event.

For an example of sublexers, see [the lexing example](https://github.com/Wybxc/parse-it/blob/parse-it-v0.4.0/parse-it/examples/lexing.rs). For exact contracts and configuration, see the [lexer reference](../reference/lexer.md).

Next: [Recursive grammars and expression trees](expressions.md).
