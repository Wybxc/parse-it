# Examples and validation

The examples are useful both for learning the API and for testing whether the generator solves real grammar problems. This chapter first helps you pick an example. The remaining sections are intended for contributors who want to reproduce correctness and performance checks.

## Choose an example to study

If you have cloned the repository, run an example from the workspace root:

```sh
cargo run -p parse-it --example config
```

| Example | Start here if you want to learn... |
| --- | --- |
| `config` | A generated lexer, a borrowing AST, left-associative expressions and labeled diagnostics |
| `brainfuck` | Simple recursive grammar, captures and repetitions |
| `calc` | Direct left recursion and operator precedence |
| `lexing` | Lexer rules, rule inclusion and a nested lexer |
| `json` | A full data format, borrowed values and modular grammar |
| `lua` | Lua 5.4 expressions, statements, a borrowing AST and editor syntax trees |
| `toml` | A structured-data subset and line recovery |
| `markdown` | Top-level fenced code blocks, ATX headings and dynamic delimiters |
| `python` | A language subset with indentation and virtual tokens |
| `c_declarations` | A C subset with recognition state and declarators |
| `language` | Borrowed ASTs, fragments, recovery, check and CST |

The [examples directory](https://github.com/Wybxc/parse-it/tree/parse-it-v0.4.0/parse-it/examples) contains the full programs. Read the scope comment and tests for each. The JSON example implements a whole format. The Lua example covers the Lua 5.4 source grammar. The other examples document their particular subsets.

## Contributor checks

The workspace uses stable Rust and MSRV 1.87. Run these commands before submitting a change:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo test --locked --workspace --all-features --all-targets
cargo test --locked --workspace --all-features --doc
```

The first two commands check style and lints. The third runs unit and integration tests and example test targets. The fourth runs the crate's rustdoc tests. Build the book with `mdbook build docs` using mdBook 0.5. It uses the optional theme and admonition preprocessors when available. The stable CI job extracts Rust blocks from the README and all book pages and runs the complete examples as doctests in a downstream Cargo crate. Partial DSL fragments are marked `rust,ignore`.

## Why compare implementations?

A parser optimization is intended to change execution cost, not grammar meaning. The codegen tests therefore include a Core Grammar interpreter and an independent recognition model that generates small DSL programs. They compare generated Rust with reference behavior and compare optimized and unoptimized variants. These tests exercise consumed positions, output, diagnostics, and recognition. A second set generates equivalent grammars using sequence associativity, capture erasure, type annotations, and left distribution without cut. Tests compare complete observations where rule and choice boundaries are unchanged. For left distribution they compare recognition, values, and consumed positions. The downstream build also instantiates a template from a separate Cargo crate. A fixed seed mutates parser and lexer DSL tokens 1,536 times and checks that rejected grammars yield compiler diagnostics.

The Rust-like language example mutates valid and invalid UTF-8 source. It compares strict parsing, checking, recovery, syntax trees, reconstructed source, diagnostic spans, and edited trees against fresh parsing. CI includes an additional grammar seed and 20,000 source mutations. To reproduce those checks:

```sh
PARSE_IT_GRAMMAR_SEED=8921 cargo test --locked -p parse-it-codegen --lib compile_sampled_grammars
PARSE_IT_FUZZ_SEED=1254 PARSE_IT_FUZZ_CASES=20000 \
  cargo test --locked -p parse-it --example language fuzz_utf8
```

When debugging a failure, record the seed and minimize both the input and the grammar. A minimized counterexample is often more valuable than another thousand random tests.

## Conformance to external specifications

### JSON (RFC 8259)

The JSON example preserves object member order, duplicate keys, and numeric lexemes. It borrows unescaped strings, decodes escaped strings including valid surrogate pairs, and rejects unpaired surrogates as its Unicode policy. This design avoids imposing a particular numeric range or duplicate-key resolution policy on the parsed representation.

The CI configuration fetches JSONTestSuite revision `1ef36fa01286573e846ac449e8683f8833c5b26a` and checks 95 accepting and 188 rejecting fixtures. The adapter rejects invalid UTF-8 before passing `&str` to the parser. Implementation-defined fixtures are not included in those two categories.

```sh
PARSE_IT_JSON_TEST_SUITE=/path/to/JSONTestSuite \
  cargo test --locked -p parse-it --example json published_conformance_corpus
```

See [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html) and the [pinned corpus](https://github.com/nst/JSONTestSuite/tree/1ef36fa01286573e846ac449e8683f8833c5b26a).

### CommonMark fenced code blocks

The Markdown example recognizes top-level fenced code blocks and ATX headings. For a fence, the opening determines the closing marker and minimum width. The lexer and rules account for indentation, line endings and an open fence ending at EOF. The language field comes from the first raw word of the info string. Other blocks remain raw lines.

CI uses 28 cases from section 4.5 of CommonMark 0.31.2, excluding the block-quote case outside the top-level grammar. The workflow verifies the downloaded corpus checksum.

```sh
PARSE_IT_COMMONMARK_SPEC=/path/to/spec.json \
  cargo test --locked -p parse-it --example markdown published_commonmark_fenced_blocks
```

See the [specification section](https://spec.commonmark.org/0.31.2/#fenced-code-blocks).

### CommonMark ATX headings

The example extracts the heading level and a borrowed slice of raw inline
content. Grammar tests cover trailing markers, escaping, CRLF and EOF.
The corpus check compares heading presence and levels for all 18 examples
in section 4.2 of CommonMark 0.31.2. Inline formatting stays in the slice.

```sh
PARSE_IT_COMMONMARK_SPEC=/path/to/spec.json \
  cargo test --locked -p parse-it --example markdown published_commonmark_atx_headings
```

See the [heading specification](https://spec.commonmark.org/0.31.2/#atx-headings).

### Lua 5.4 source syntax

The Lua example parses the full statement and expression grammar on UTF-8
sources. Its handwritten lexer handles long brackets, escapes and numeric
lexemes. Grammar file modules separate statements and expression precedence,
and a template supplies left-associative levels. The entry uses
`ParseIt::with_limits` for its precedence layers. Source
literals retain their raw spelling. Compilation and static scope checking
are separate from this syntax front end. [Lua 5.4 Reference Manual](https://www.lua.org/manual/5.4/manual.html#9)

Run the example on a file to print its AST:

```sh
cargo run --locked -p parse-it --example lua -- path/to/program.lua
```

The tests compare the example with `luac -p` from Lua 5.4.9. They cover
32 official UTF-8 chunks, the 55 valid and invalid combinations generated
from small specimens, and recovery on damaged source. One official source
contains non-UTF-8 bytes. The test adapter records it outside the `&str`
coverage. The fixtures are parsed without running their programs.
[Official Lua test suites](https://www.lua.org/tests/)

```sh
PARSE_IT_LUA_TEST_SUITE=/path/to/lua-5.4.9-tests \
PARSE_IT_LUAC=/path/to/lua-5.4.9/src/luac \
  cargo test --locked -p parse-it --example lua
```

## Measure performance responsibly

Use the benchmark to study several different costs rather than drawing a conclusion from one small file:

```sh
PARSE_IT_BENCH_CASES=20 cargo bench --locked -p parse-it --bench parsing
cargo build --locked --examples --timings
```

The benchmark covers JSON construction and recognition, a 100,000-term chain, repeated failed alternatives, nesting, borrowing, malformed input, and lexer scanning. It reports elapsed time, allocation calls, and peak simultaneously allocated bytes above the warmed baseline. The process-wide allocation counter adds measurement overhead. Cargo timings measure build costs, not parse throughput.

One lexer case deliberately uses `a*b` before `a` on all-`a` input. Both scanners return one short token per byte. The previous implementation repeatedly inspected the same failed tail; the newer one records failed automaton configurations. Historical local measurements recorded in the repository at this revision (optimized Apple Silicon build, 12 iterations per size) were:

| Input bytes | Rescanning | Failed-configuration table |
| ---: | ---: | ---: |
| 1,024 | 3.075 ms | 0.043 ms |
| 2,048 | 11.416 ms | 0.082 ms |
| 4,096 | 45.441 ms | 0.160 ms |

The table used about 139 KB additional peak allocation at 4,096 bytes. These are a specific adversarial benchmark's historical measurements, not a general throughput claim or a cross-machine guarantee. The regression test compares expanded automaton configurations rather than timing. See [Lexer selection and effects](../semantics/lexer.md) for the scoped complexity argument.

When comparing other libraries, match their work: use the same input, equivalent grammar, tokenization, output representation, and error-handling requirements. Separate cold initialization from repeated parsing, and report toolchain, hardware and corpus.


### Lexer backend comparison

```sh
cargo run --release --locked --manifest-path benchmarks/lexer/Cargo.toml
```

The benchmark verifies tokens and byte spans before timing the hot
workload of keywords, identifiers, numbers, operators and whitespace.
Each runtime stage computes the same checksum. An optimized Apple Silicon
run with Rust 1.95 produced these measurements.

| Executor | Warm throughput | Cold first token |
| --- | ---: | ---: |
| Thompson NFA | 31.4 MiB/s | 13.4 µs |
| Dense DFA | 104.0 MiB/s | 32.1 µs |
| Embedded Dense DFA | 115.8 MiB/s | 1.0 µs |
| Logos 0.16.1 | 1,062.0 MiB/s | — |
| Dense selector with lexer state and spans | 136.3 MiB/s | — |
| Parse It lexer and token buffer | 62.4 MiB/s | — |
| Logos adapter and Parse It token buffer | 95.3 MiB/s | — |

The cold measurements time a fresh thread's first selector invocation
after launching the thread. The NFA used 2,176 bytes and the dense
automaton 3,172 bytes by the library's heap-size estimate. One endian
image contains 3,836 bytes. The embedded module took about 137 µs to
expand and rendered about 20 KB of macro output, compared with 54 µs
and 2.3 KB for the default module. Its output includes both endian images
and rustc compiles the selected one. The size is the printed expansion.
The benchmark includes a working `LexIt` adapter for these stateless
Logos rules. Applications can choose the adapter when the lexer already
defines their tokenization contract. [Logos Handbook](https://logos.maciej.codes/)

For profiling, set `PARSE_IT_LEX_PROFILE` to `selector`, `dense`, `buffer`
or `logos` and raise `PARSE_IT_LEX_CASES`. A 1 ms sampling run of the
original dense stage found its largest hot spot in `DenseMatcher::search`.
The buffered stage also spent time in token-buffer lookup and span
construction. After moving the priority lookup to the final accepting
endpoint, the median generated dense throughput went from 81.4 to
92.5 MiB/s across three alternating 270-scan trials. The dense selector
went from 86.2 to 97.2 MiB/s, and the buffered stage from 54.3 to
58.9 MiB/s. The [lexer semantics chapter](../semantics/lexer.md) gives the
selection and failed-continuation contracts preserved by the change.

### Derivations and source edits

The parser benchmark compares equal outputs for a 301-node mutual
recursion, a dependent list of 1,024 spanned strings, and an editor
alternating insertion and deletion at the start of a 4,096-character
document. In one 20-iteration Apple Silicon run, it measured the
following time, allocation count and additional peak bytes.

| Workload | Mode | ms/op | Allocations/op | Peak bytes |
| --- | --- | ---: | ---: | ---: |
| Mutual recursion | Eager | 1.373 | 46,371 | 57,230 |
| Mutual recursion | Deferred | 0.086 | 1,844 | 84,400 |
| Dependent list | Eager | 0.259 | 2,078 | 241,844 |
| Dependent list | Deferred | 0.478 | 13,397 | 590,536 |
| Character-stream edit | Fresh pass with tree sharing | 2.033 | 28,758 | 2,589,536 |
| Character-stream edit | Suffix replay with tree sharing | 2.885 | 20,583 | 3,277,856 |

Plan allocation can dominate inexpensive dependent-list actions, so
deferred construction remains opt-in. Character-stream replay saved
allocations in this edit workload, while cache relocation and syntax
trace work increased elapsed time and peak memory.

The editor tests compare 900 successive UTF-8 edits across generated and
character lexers with fresh syntax passes. They check structure,
diagnostics and completion. Additional cases exercise lookahead and
lexer reads beyond consumed text. Replay statistics track reused
computations separately from tree sharing.

```sh
cargo test --locked -p parse-it --test lex_backends --test incremental --test derivation
```

### Architecture convergence comparison

The same benchmark harness, including a singleton seed-growth workload,
was built against the pre-convergence revision `2d99d07` and the new
compiler. On arm64 macOS with Rust 1.95.0, five alternating process trials
ran 60 measured operations per workload. The table reports the median
from baseline to current, with additional live heap bytes at the peak.

| Workload | ms/op | Allocations/op | Peak bytes |
| --- | ---: | ---: | ---: |
| Mutual recursion, eager | 1.226 → 1.252 | 46,371 → 46,371 | 57,230 → 57,230 |
| Mutual recursion, deferred | 0.087 → 0.087 | 1,844 → 1,844 | 84,400 → 84,400 |
| Dependent list, eager | 0.255 → 0.255 | 2,078 → 2,078 | 241,844 → 241,844 |
| Singleton seed growth | 0.170 → 0.158 | 15 → 16 | 197,652 → 197,856 |
| Loop-lowered operator chain | 5.472 → 5.492 | 19 → 19 | 25,166,024 → 25,166,024 |
| JSON parse | 3.058 → 3.082 | 16,419 → 16,419 | 1,737,306 → 1,737,306 |
| JSON check | 4.138 → 4.134 | 20,532 → 20,532 | 5,294,834 → 5,294,834 |
| Relocated syntax edit | 1.242 → 1.312 | 20,583 → 20,583 | 3,277,856 → 3,277,856 |
| Borrowed list output | 2.933 → 3.155 | 4,126 → 4,126 | 12,648,672 → 12,648,672 |

Three alternating clean `cargo build --offline --locked -p parse-it
--examples` runs per version, with four build jobs, had medians of 6.938 s
and 7.546 s. The clean build, relocated edit and borrowed-list timing
were higher in this comparison. The directly loop-lowered chain and JSON
were within one percent. Run the parser benchmark with
`PARSE_IT_BENCH_CASES=60` to repeat the measurements on another machine.
The [pre-convergence revision](https://github.com/Wybxc/parse-it/commit/2d99d07)
is the baseline for this comparison.

### Semantic refinement comparison

The same harness was run against `cdda378` and the refinement on arm64
macOS with Rust 1.95.0. Each runtime entry is the median of five
alternating process trials, with 60 operations per trial. Peak bytes are
additional live heap above the workload's initial allocation level.

| Workload | ms/op | Allocations/op | Peak bytes |
| --- | ---: | ---: | ---: |
| Mutual recursion, eager | 1.671 → 1.728 | 46,371 → 46,371 | 57,230 → 32,654 |
| Mutual recursion, deferred | 0.095 → 0.091 | 1,844 → 1,543 | 84,400 → 63,920 |
| Dependent list, eager | 0.317 → 0.330 | 2,078 → 2,078 | 241,844 → 143,540 |
| Dependent list, deferred | 0.683 → 0.592 | 13,397 → 11,339 | 590,536 → 524,824 |
| Borrowed list output | 4.709 → 3.618 | 4,126 → 4,126 | 12,648,672 → 6,357,216 |
| Loop-lowered operator chain | 7.855 → 6.627 | 19 → 19 | 25,166,024 → 12,583,112 |
| JSON parse | 3.986 → 3.630 | 16,419 → 16,419 | 1,737,306 → 1,147,482 |
| JSON check | 6.419 → 5.490 | 20,532 → 20,532 | 5,294,834 → 4,901,618 |
| Full syntax construction | 1.760 → 1.849 | 28,735 → 28,735 | 2,589,728 → 2,327,584 |
| Fresh syntax edit | 2.257 → 2.025 | 28,758 → 28,735 | 2,589,536 → 2,327,360 |
| Relocated syntax edit | 2.425 → 1.158 | 20,583 → 8,266 | 3,277,856 → 2,654,088 |

The edit workload alternates adding and removing `é` at the beginning of a
4,096-character document. In the insertion case, the baseline and the
refinement both reuse 4,096 character-rule evaluations. The refined cache
shares relative subtrees, so it spends less time and memory replaying
those results and keeping token identities. The timed edit excludes
an exhaustive traversal of the returned positioned tree. Full syntax
construction and the two eager cases in the table took longer in this
batch while using less peak heap. Runtime varied across batches. The
earliest comparison measured 1.180 → 0.681 ms for relocated edits and
recorded the same allocation counts.

Three alternating clean builds of all examples with four jobs had
medians of 11.551 s and 10.565 s. Individual baseline runs ranged from
10.261 s to 12.177 s, and refinement runs ranged from 10.050 s to 10.566 s.
The measurements describe this machine and workload. To repeat the
runtime comparison, run `PARSE_IT_BENCH_CASES=60 cargo bench --locked
-p parse-it --bench parsing` in both checkouts.
[Comparison baseline](https://github.com/Wybxc/parse-it/commit/cdda378).

### 0.4 release baseline

The release baseline compares strict list parsing, lexer throughput, JSON,
recovery, and syntax edits with a full tree traversal. It includes memory,
clean build times, and conditions for reproducing the measurements.
[0.4.0 release readiness](https://github.com/Wybxc/parse-it/blob/parse-it-v0.4.0/docs/release-readiness.md#performance-baseline).

### Machine-checked grammar model

The semantics chapters contain the Rocq model in Markdown. For an optional
proof check with Rocq or Coq installed, run `python3 docs/check-semantics.py`.
The abstract model and generated-code differential tests exercise different
observations. See [Parser and capture semantics](../semantics/parser.md).
