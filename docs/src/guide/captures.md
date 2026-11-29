# Combining expressions and capturing values

A grammar describes what to match. A capture describes which parts of the successful match are returned to your Rust action. They are related, but they are not the same thing. Separating them is one of the central design choices in Parse It.

## Sequence and choice

Consider a pair of numbers, written `(12,34)`. Assume a rule `Number -> u64` from the previous chapter. We could describe the pair as:

```rust,ignore
Pair -> (u64, u64) {
    '(' Number ',' Number ')' => self,
}
```

Every terminal has to match. Nevertheless, the result is just two numbers: the parentheses and comma are *silent*. `Number` is a rule call and is *loud*, so its value is kept.

A sequence matches left to right. A choice matches the first alternative that succeeds. Rules themselves have ordered alternatives; within an expression, write `[A | B]` for a choice.

For example, these two productions are not interchangeable:

```rust,ignore
Prefix -> u8 {
    'a' => 1,
    'a' 'b' => 2,
}
```

On `ab`, the first production already succeeds. The second production will not be selected, and a complete parse fails because `b` is left over. Put the longer alternative first if that is what you intend. Parse It can warn about obvious shadowing.

## The default capture conventions

A grammar expression has zero or more capture slots. A slot holds one Rust value. No slots materialize as `()`, one slot as its value, and several slots as a flat tuple.

| Expression | Default capture |
| --- | --- |
| `'('` or `"let"` | None |
| `Number` | The rule's result |
| `<char>` | A value converted from the token |
| `Token::Number(n)` | The bound `n` |
| `Token::Punct` | None (no bound variables) |
| Lookahead, `empty`, `end`, cut | None |

The generator concatenates slots from neighboring expressions. With rules `A -> X`, `B -> Y`, `C -> Z`, both `A (B C)` and `(A B) C` return `(X, Y, Z)`. A tuple returned by a rule occupies **one** slot: a rule returning `(X, Y)` followed by `C` returns `((X, Y), Z)`.

## Override a default

Use `@` when the literal itself is useful:

```rust,ignore
Operator -> char {
    @['+' | '-' | '*' | '/'] => self,
}
```

Use `~` when a rule's value is not useful:

```rust,ignore
Line -> String {
    ~Indent Word ~EndOfLine => self,
}
```

Here `Indent`, `Word`, and `EndOfLine` stand for rules in your own grammar. `~` discards a value, not the matching requirement. If `Indent` fails, the line still fails. An action or predicate needed to recognize an erased expression may still run.

## Give values names

Names are useful when an action constructs a record or enum. For the pair example:

```rust,ignore
Pair -> (u64, u64) {
    '(' x:Number ',' y:Number ')' => (x, y),
}
```

`x` and `y` are ordinary Rust variables in the action. A name on a literal also keeps the literal's natural value. Naming a group packs its captures into a single value. For repetitions, name the whole repetition rather than trying to use an inner variable outside its scope.

```rust,ignore
Numbers -> Vec<u64> {
    head:Number tail:(',' Number)* => {
        let mut result = vec![head];
        result.extend(tail);
        result
    },
}
```

Using both `self` and a named part of it can require copying that part. If the value is move-only, prefer using the named values rather than consuming the entire aggregate too.

## Optional and repeated values

If a rule `Word` returns `String`, the following expressions return different types:

| Expression | Matching behavior | Result |
| --- | --- | --- |
| `Word?` | Zero or one | `Option<String>` |
| `Word*` | Zero or more | `Vec<String>` |
| `Word+` | One or more | `Vec<String>` |
| `Word{2}` | Exactly two | `Vec<String>` |
| `Word{1,3}` | Between one and three | `Vec<String>` |

Repetitions are greedy. They stop when the next ordinary match fails, not when a later expression would prefer a shorter match. If a repeated body is silent, no vector of discarded values needs to be returned. An unbounded repeat must advance at every successful iteration; `empty*`, for example, cannot be allowed to loop forever. Finite repetition can count empty successes within the resource limit.

## Peek without consuming input

`&P` requires `P` to match, and `!P` requires it to fail ordinarily. Neither consumes input or returns a value. This is called lookahead. For example, with `CharLexer`, the rule below matches all characters before the first newline, without consuming that newline:

```rust,ignore
LineText -> &'src str {
    Lexeme<(!'\n' ~<char>)*> => self,
}
```

`<char>` matches a convertible character token. `Lexeme` returns the original source range. The negative lookahead stops the loop just before a newline; at EOF the character match fails. Lookahead does not swallow hard errors such as unrecoverable lexical failures.

## Keep source locations

Sometimes a value is not enough. If a later compiler pass rejects a number, it needs to know where the number came from. Wrap the expression in `Spanned<P>` to obtain `Spanned { value, span }`. `Lexeme<P>` instead returns the matched source slice.

```rust,ignore
LocatedNumber -> parse_it::Spanned<u64> {
    Spanned<Number> => self,
}
```

A span is a half-open UTF-8 byte range. The range of a consuming expression begins at its first token and ends at its last token. It includes intervening whitespace but excludes leading and trailing trivia skipped by a lexer.

Next: [From characters to tokens](lexing.md). We will stop spelling out every digit and space by hand.
