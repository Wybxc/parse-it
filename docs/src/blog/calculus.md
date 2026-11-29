# Parser Calculus: Monads, and more

Why does Parse It let us write `'(' Expr ')' => self` instead of explicitly throwing away the two parentheses? The answer involves a small algebra hiding behind an ordinary grammar. We will start from a parser as a function, discover functors and monads along the way, and then see why they are not quite enough to describe the interface we want.

This article is independent of the tutorial. You need only basic Rust and the idea of a function; no prior knowledge of category theory is assumed. The code in the mathematical sections is pseudocode, not an alternative Parse It API.

## 1. What is a parser, really?

Imagine a calculator that reads `12+3`. It is tempting to describe a parser as a function `String -> Expr`. But that loses two important pieces of information. Not every string is a valid expression, and a smaller parser may be responsible for only part of the input. The number parser, for example, should read `12` and leave `+3` for another parser.

For this article, fix an input token sequence and let `Pos` be the index of the next token. A pure parser returning a value of type `A` is described by

```text
Parser<A> = Pos -> Result<(A, Pos), Mismatch>
```

A success returns a value and the next position. A mismatch returns no committed position. This last choice is important: speculative parsing can try another alternative from its original position. We are working in a pure, terminating fragment; real Parse It also tracks diagnostics, effects, resource limits, and hard failures.

Now define a primitive `just('a')`. It reads the next character token, returns `'a'` and advances if the character matches, otherwise it fails. Define `pure(value)` to return a value without consuming anything. Define `fail` to fail without producing a value. With these primitives we can build more complicated parsers.

## 2. Change the result, not the match: Functor

Suppose `digits` recognizes a sequence of decimal characters and returns `Vec<char>`. We want the resulting text as a `String`. There is no need to change the matching logic. Instead, transform the returned value.

```text
map : Parser<A> × (A -> B) -> Parser<B>

map(p, f)(i) =
    match p(i):
        Ok(a, j) -> Ok(f(a), j)
        Err      -> Err
```

In Rust this is familiar from `Option::map`, `Result::map`, and iterator mapping. A parser has a similar structure. The `map` operation preserves failure and cursor movement but transforms successful values.

For pure functions we have two useful equations:

```text
map(p, identity) = p
map(map(p, f), g) = map(p, g ∘ f)
```

A type constructor with a lawful mapping operation is a **Functor**. There is nothing mysterious here: the equations say mapping the identity does nothing and mapping twice is equivalent to mapping the composed function once.

In Parse It, a production with an ordinary `=>` action has this flavor. A fallible `=>?` action is different because its conversion can affect whether the parse succeeds.

## 3. Combine independent parsers: Applicative structure

Now suppose a pair consists of an `A` followed by a `B`. Define

```text
then : Parser<A> × Parser<B> -> Parser<(A, B)>
```

Run the first parser. On success, run the second from its end position. Return both values. On either failure, the entire sequence fails.

This is an instance of **Applicative** composition: the two parser expressions are known in advance, and their successful values are combined. Together with `pure` and `map`, it is enough to describe many ordinary grammar productions.

For example:

```text
then(just('('), then(expression, just(')')))
```

would return a value with type `(char, (Expr, char))`. We can map it to `Expr` by extracting the middle part. This works, but we will shortly discover that doing this manually for every production is not especially pleasant.

## 4. Choose the next parser using an earlier value: Monad

Sometimes the next parser is not known in advance. Imagine `3:aaa`, where the first number tells us how many following characters to read. We need to match the prefix, inspect the number, and then choose a parser that repeats exactly that many times.

```text
bind : Parser<A> × (A -> Parser<B>) -> Parser<B>

bind(p, f)(i) =
    match p(i):
        Ok(a, j) -> f(a)(j)
        Err      -> Err
```

The difference from `map` is that `f` returns another parser rather than an ordinary value. This operation is called `bind` (often `flat_map` in programming libraries). With `pure`, it satisfies the familiar monad equations in our pure fragment:

```text
bind(pure(a), f)           = f(a)
bind(p, pure)              = p
bind(bind(p, f), g)        = bind(p, a -> bind(f(a), g))
```

Each equation can be checked by expanding the definition and considering whether the first parser succeeds. A parser with this structure is a **Monad**. Ordinary sequencing is a special case: the next parser does not depend on the first value, except for combining the results.

Parse It's value-parameterized rules express a restricted, statically structured form of dependent sequencing:

```rust,ignore
Array -> Vec<char> {
    n:Length ':' items:Elements(n) => items,
}
Elements(n: usize) -> Vec<char> {
    @'a'{n} => self,
}
```

The argument `n` is known only during parsing, but the rule structure and output types are known during generation. That gives the compiler more information than a completely opaque runtime function returning an arbitrary parser. The grammar also preserves Rust's move and borrow rules.

## 5. Choice is a separate operation

A monad tells us how to sequence computations. It does not, by itself, tell us how to choose between alternative grammars. Parse It uses PEG-style ordered choice. Write `p ⊕ q`: attempt `p` first, and if it fails ordinarily, attempt `q` from the original position.

For pure deterministic parsers, ordered choice is associative and idempotent. It is not commutative. Nor can we distribute sequence through choice in every direction. Consider `p` matching `a`, `q` matching `ab` as two character tokens, and `r` checking EOF. On `ab`:

```text
(p ⊕ q) r        fails: p succeeds early, r fails afterward
p r ⊕ q r        succeeds: the whole first branch fails, then q r succeeds
```

This is a small example of why parsing is not merely regular-language algebra. A successful prefix is observable, and choice is committed to that local success. Lookahead gives yet another operation: test a match without consuming it. Repetition adds greediness and a progress condition. Monadic sequencing is useful, but it is only one component of a richer grammar algebra.

For the exact scope of these equations and their exceptions, see [Parser and capture semantics](../semantics/parser.md).

## 6. The awkward parentheses

Return to the parenthesized expression. In a generic combinator language we could define two useful variants of sequencing:

```text
then_ignore : Parser<A> × Parser<B> -> Parser<A>
ignore_then : Parser<A> × Parser<B> -> Parser<B>
```

Both still perform two matches. They only differ in the value returned. With them, we can recognize `'(' Expr ')'` and keep just the middle value.

A human reading a grammar rarely wants to think about these distinctions for every piece of punctuation. In a calculator, parentheses are syntactically essential but normally not part of the AST. The same goes for commas, braces, and many keywords. We want the grammar generator to infer reasonable capture behavior while leaving the author in control.

The key is to stop treating every successful parser result as an equally important capture. Give each grammar expression a list of *visible* typed values instead.

## 7. Capture algebra: the empty capture is an identity

Let a capture shape be a list of Rust types. A punctuation literal has shape `[]` by default; a rule returning `Expr` has shape `[Expr]`. When two expressions are sequenced, concatenate their capture lists.

```text
capture(p q) = capture(p) ++ capture(q)
```

List concatenation has two laws that are useful to us:

```text
[] ++ C = C = C ++ []
(A ++ B) ++ C = A ++ (B ++ C)
```

The empty list is the identity, and the operation is associative. These are the laws of a monoid. In fact, ordered lists of types form the free monoid over types. This is the mathematical reason parentheses can disappear from the output without disappearing from the grammar:

```text
capture('(' Expr ')') = [] ++ [Expr] ++ [] = [Expr]
```

Only after computing the capture shape do we materialize it into a Rust value: zero slots become `()`, one slot becomes its value, and multiple slots become a flat tuple. A tuple already returned by a called rule remains one slot.

This is more precise than a rule saying “terminals are unimportant.” Typed terminals capture values, and token patterns capture their bound variables. Literals are merely silent by default. `@` lets you keep a literal; `~` lets you ignore a loud expression. Optional and repeated expressions pack each iteration's shape into an `Option` or `Vec`; silent repetition needs no visible vector. Named captures introduce bindings and can deliberately pack groups.

The result is a simpler grammar notation:

```rust,ignore
Parenthesized -> Expr {
    '(' Expr ')' => self,
}
Operator -> char {
    @['+' | '-'] => self,
}
Arguments -> Vec<Expr> {
    '(' Separated<Expr, ','> ')' => self,
}
```

Notice that `self` in the first rule is an `Expr`, in the second a `char`, and in the third a vector. The author writes the grammar, and the compiler follows a regular algebraic convention instead of requiring an explicit `ignore_then` at each step.

## 8. What a generator can do with algebra

Capture shapes are not only ergonomic. A template such as `CommaItems<Item> -> Vec<Item::Output>` can project an inferable grammar argument's result type. A silent repeated match need not allocate a vector. A check-only entry can omit construction of values that are not used for recognition. A direct dispatch can skip impossible alternatives when their required heads are provably disjoint.

But the distinction between *erasing a visible value* and *erasing its computation* is important. If a value determines a repetition count, it must still be computed in recognition mode. If a conversion can fail, eliminating it can change acceptance. If an action mutates state, rewriting a parser can alter the effect even if the same tokens match. This is why a usable grammar algebra must eventually account for context, state, diagnostics and failure control too.

## 9. The point of the calculus

We started with a parser as a function, then used map, sequence and dependent sequencing to explain several familiar abstractions. Ordered choice added its own rules. Capture shape provided a different algebra that directly improved the syntax of a parser generator. Neither monads nor any one algebra explains every aspect of parsing by itself.

The useful question is not “is a parser a monad?” but “which operations are we composing, what observations matter, and which laws do those operations satisfy?” When we can answer that, we can design a better DSL and a better compiler at the same time.

Further reading: the [parser semantics](../semantics/parser.md) chapter develops recognition and capture laws; [effects and execution modes](../semantics/effects.md) explains transactions, caching and multiple interpretations; [lexer selection and effects](../semantics/lexer.md) studies the corresponding separation of selection and actions on the lexer side.
