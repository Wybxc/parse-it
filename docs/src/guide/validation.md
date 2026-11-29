# Examples and validation

The examples exercise features that need more than a single grammar rule.

| Example | Features exercised |
| --- | --- |
| `brainfuck`, `calc` | Captures, recursion and expression precedence |
| `json`, `toml` | Structured data, reusable list rules, lexer composition and line recovery |
| `markdown` | CommonMark top-level fences, context and a closing delimiter derived from the opening |
| `python` | Stateful indentation, virtual tokens and a grammar fragment |
| `c_declarations` | Transactional typedef names and left-recursive declarators |
| `language` | Borrowed AST, bounded recovery, grammar fragments, syntax checking and lossless trees |

Run an example with `cargo run -p parse-it --example python`. The JSON example
implements a whole format. For the other examples, each source file describes
its supported language fragment.

## Correctness checks

```sh
cargo test --locked --workspace --all-features --all-targets
cargo test --locked --workspace --all-features --doc
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
```

The codegen test suite interprets character-token Core Grammar and compares
values and consumed positions with generated Rust. Other differential tests
compare optimized and unoptimized grammars, including their diagnostics and
recovery reports. Rust action bodies outside the interpreter's finite model
are covered by the generated-parser integration tests.

The Rust-like language example has a seeded UTF-8 mutation test. Set
`PARSE_IT_FUZZ_SEED` to replay a seed and `PARSE_IT_FUZZ_CASES` to change the
number of cases. It checks strict and recovery agreement, syntax losslessness,
and diagnostic range validity after Unicode and token edits. It also
compares the updated CST with a fresh parse after each edit.

```sh
PARSE_IT_FUZZ_SEED=1254 PARSE_IT_FUZZ_CASES=20000 \
  cargo test --locked -p parse-it --example language fuzz_utf8
```

Build this book with `mdbook build docs` using mdBook 0.5. The book loads the
optional theme and admonition preprocessors when they are installed.

## JSON conformance

The JSON example accepts a complete JSON value and preserves object member
order, duplicate keys and numeric lexemes. Strings without escapes borrow
from the source. Escape decoding combines valid surrogate pairs. The
lexer rejects unpaired surrogates as its Unicode policy. [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html)

CI fetches the fixed JSONTestSuite revision
`1ef36fa01286573e846ac449e8683f8833c5b26a` and checks its 95 accepting and 188
rejecting cases. Invalid UTF-8 is rejected by the test adapter before passing
a source to the Rust `&str` parser. Implementation-defined fixtures remain
outside these two categories. [JSONTestSuite](https://github.com/nst/JSONTestSuite/tree/1ef36fa01286573e846ac449e8683f8833c5b26a)

```sh
PARSE_IT_JSON_TEST_SUITE=/path/to/JSONTestSuite \
  cargo test --locked -p parse-it --example json published_conformance_corpus
```

## CommonMark fenced blocks

The Markdown example implements top-level fenced code blocks. The opening
determines the closing marker and minimum width. The example handles
indentation, both fence markers, line endings, and fences that end at EOF.
It preserves other lines as raw text, with the language field taken from the
first raw word of the info string. CI compares its fenced-code projection
with 28 cases from section 4.5 of CommonMark 0.31.2. The block quote case is
outside the top-level grammar. [CommonMark fenced code blocks](https://spec.commonmark.org/0.31.2/#fenced-code-blocks)

```sh
PARSE_IT_COMMONMARK_SPEC=/path/to/spec.json \
  cargo test --locked -p parse-it --example markdown published_commonmark_fenced_blocks
```

## Benchmarks

```sh
PARSE_IT_BENCH_CASES=20 cargo bench --locked -p parse-it --bench parsing
cargo build --locked --examples --timings
```

The benchmark measures AST construction and recognition for the same JSON
input, a 100,000-term chain, repeated failed alternatives, nested grammar
calls, borrowed values and damaged input. Output shows elapsed time,
allocation calls and peak simultaneously allocated bytes above the warm
baseline. The process-wide allocation counter also adds measurement overhead.
Use Cargo's timings output to examine the host macro compiler and downstream
example builds separately from parse throughput.

The lexer benchmark also scans `a*b` before `a` on all-`a` inputs. Both
implementations emit one identical short token per byte. A local optimized
Apple Silicon build gave these averages over 12 iterations per input size.

| Input bytes | Rescanning | Failed-configuration table |
| ---: | ---: | ---: |
| 1,024 | 3.075 ms | 0.043 ms |
| 2,048 | 11.416 ms | 0.082 ms |
| 4,096 | 45.441 ms | 0.160 ms |

The table used about 139 KB of additional peak allocation at 4,096 bytes.
The reproducible regression test compares automaton work instead of timing.
See the [lexer semantics](../semantics/lexer.md) for the supported complexity
claim.
