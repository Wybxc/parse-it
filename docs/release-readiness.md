# Parse It 0.4.0 release readiness

The release candidate is on `codex/dev` for maintainer review. The frozen
scope covers the Rust DSL, typed captures and modules, borrowed and move-only
output, generated lexers, direct and mutual left recursion, managed effects,
diagnostics, recovery, check-only parsing and lossless syntax trees. The
compatibility boundary covers the supported Rust APIs and grammar semantics.
Deferred construction and `SyntaxSession` are experimental. Generalized
determinism, defunctionalization, cross-crate grammar interfaces, and broader
incremental strategies are later work. [Runtime reference](src/reference/runtime.md) ·
[Grammar reference](src/reference/grammar.md).

## Correctness and CI

| Contract | Candidate checks |
| --- | --- |
| Recognition and optimization | The Core Grammar interpreter and independent sampled grammars compare optimized, unoptimized and check results. Strict syntax recognition and recovery have separate assertions. CI also runs grammar seed 8921 and 20,000 UTF-8 source mutations at seed 1254. |
| Recursion, cuts and limits | The integration suite checks direct and mutual seeds, nullable prefixes, cut and lookahead boundaries, repair replay, unbounded progress guards and resource-limit errors. |
| Effects, ownership and memoization | Tests cover checkpoints across streams, lookahead and branch rollback, failed complete inputs, borrowed and move-only outputs, and memo replay of diagnostics, inspected ranges and depth limits. |
| Losslessness and edits | Tests reconstruct valid and invalid input, compare syntax and diagnostics after edits with fresh parsing, and check unchanged and shifted source-token identities. |
| Invalid DSL and modules | Codegen tests cover 1,536 deterministic token mutations plus explicit structural errors. A downstream Rust 1.87 build checks a missing rule in a `.pit` file and an invalid lexer regex for the expected diagnostics. Core tests cover file modules, scopes, macro hygiene and renamed runtime paths. |
| External examples | JSONTestSuite, the CommonMark 0.31.2 fence and ATX cases, and Lua 5.4.9 source chunks checked against `luac` run in Linux CI. The short configuration example checks borrowed names, left associativity, labeled errors and integer overflow. |

The first candidate passed all five jobs on GitHub Actions, including Linux
stable and 1.87.0, stable core tests on macOS and Windows, and the release
archive job. The report and benchmark follow-up run through the same job
matrix. [Verified candidate run](https://github.com/Wybxc/parse-it/actions/runs/46329086003) ·
[codex/dev runs](https://github.com/Wybxc/parse-it/actions/workflows/test.yml?query=branch%3Acodex%2Fdev).

The README and book examples passed as downstream doctests in CI. The local
checks also included an mdBook build and the Rocq grammar model.

## Release archives

All three crates use version `0.4.0`, share workspace metadata and MSRV, and
pin the internal protocol through exact registry requirements. The order is
`parse-it-codegen` → `parse-it-macros` → `parse-it`. The check lists each package,
verifies the normal packaged build with Cargo's staged registry, and checks
the normalized manifests and shipped README, license, and grammar fixtures.
It also builds and runs independent edition 2021 and 2024 consumers with
Rust 1.87.0. Both start without a lockfile and use the unpacked archives for
the three unpublished crates. The remainder of the dependency graph resolves
from crates.io using each edition's default resolver. [Cargo package](https://doc.rust-lang.org/cargo/commands/cargo-package.html).

```sh
rustup toolchain install 1.87.0 --profile minimal
cargo package --locked --list -p parse-it-codegen
cargo package --locked --list -p parse-it-macros
cargo package --locked --list -p parse-it
python3 ci/check-packages.py
```

The installed dependency, book, migration instructions, and API reference
target 0.4.0. Before crates.io carries that release, the archive check above
exercises the candidate. The changelog holds the prepared 0.4.0 notes under
`Unreleased` so Release-plz can add the dated 0.4.0 heading in its PR.

## Performance baseline

Measured with Rust 1.95.0 on an Apple M4 MacBook Pro (arm64, macOS 26.4,
16 GB RAM). The standalone harness checks that all implementations return the
same `Vec<u32>` for 4,096 comma-separated ASCII decimal integers, with 1–5
digits per integer and no whitespace. The valid input is 23,853 bytes. The
late-error input adds `,!`. A verifier also checks empty input, trailing
commas, out-of-range token lengths, non-ASCII digits, and other boundary
cases. Parse It 0.3.0 uses its published crate and explicitly checks the
remaining input to match the 0.4 complete-parse semantics. Error benchmarks
require the same rejection. Diagnostic detail varies by implementation.

Throughput is the median of seven batches of 64 operations after warm-up.
Peak is additional live allocation bytes in a separate instrumented run,
including simultaneous old and new capacities during reallocation. Clean
builds are the median of three offline release builds with four Cargo jobs,
one engine and a fresh target directory per run. They include compilation of
that engine's dependencies and exclude dependency downloads.

| Parser | Valid MiB/s | Late error MiB/s | Valid peak KiB | Late-error peak KiB | Clean build s |
| --- | ---: | ---: | ---: | ---: | ---: |
| Parse It 0.3.0 | 108.21 | 106.00 | 508.1 | 508.1 | 6.76 |
| Parse It 0.4.0 | 38.23 | 38.06 | 392.2 | 784.2 | 8.37 |
| Pest 2.8.3 | 168.40 | 189.26 | 962.2 | 962.2 | 2.43 |
| Chumsky 0.12.0 | 795.56 | 797.17 | 24.0 | 24.0 | 2.10 |
| Handwritten Rust | 565.29 | 559.90 | 24.0 | 24.0 | 0.21 |

On this workload, 0.4's valid median was 595 µs versus 210 µs for 0.3.
The isolated lexers emitted equivalent tokens at 173 µs and 156 µs
respectively, so the lexing difference accounts for only about 17 µs of the
385 µs gap. Most of the additional time is in the parsing path that buffers
tokens with spans and records inspection, position and failure details. The
valid input fits 8,192 buffered entries including EOF. The extra separator and
token in the failed input cross that buffer capacity and raise peak memory in
this case. The 0.4 result therefore shows both a valid-input heap saving and
a late-error memory cost for this input size.

The existing Logos 0.16.1 comparison checks the same token kinds and spans
across lexers. It also times scanning through the Parse It input buffer, which
makes the impact of buffering visible. JSON and syntax-edit measurements
below come from the workspace benchmark. The edit alternates inserting and
deleting `é` at the beginning of a 4,096-character document. Each edit variant
with a walk visits every positioned syntax element and checks equivalent
trees and diagnostics after the run.

Median of three process trials, each with 80 lexer scans and 60 operations per workspace workload.

| Lexer stage | Warm throughput (MiB/s) |
| --- | ---: |
| Parse It generated dense lexer | 107.8 |
| Logos direct | 1012.3 |
| Parse It dense lexer through its token buffer | 68.2 |
| Logos adapter through the same token buffer | 102.2 |

| Workspace workload | ms/op | Allocations/op | Peak KiB |
| --- | ---: | ---: | ---: |
| JSON AST, 1,024 objects | 2.642 | 16,419 | 1,120.6 |
| JSON check, same input | 3.562 | 20,532 | 4,786.7 |
| Recover 300 malformed statements | 0.122 | 1,234 | 248.7 |
| Fresh syntax tree and full walk | 1.247 | 28,748 | 2,273.0 |
| Fresh edit with tree sharing | 1.292 | 28,735 | 2,272.8 |
| Relocated edit with tree sharing | 0.672 | 8,266 | 2,591.9 |
| Fresh edit with sharing and full walk | 1.321 | 28,748 | 2,272.8 |
| Relocated edit with sharing and full walk | 0.894 | 16,472 | 2,591.7 |

The longest-match failed-tail workload measured 24, 47, 102 µs for 1,024,
2,048 and 4,096 bytes. JSON check used more time and heap on this corpus.
The grammar still evaluates fallible conversions in check mode.

```sh
cargo run --release --locked --manifest-path benchmarks/release/Cargo.toml
cargo run --release --locked --manifest-path benchmarks/release/Cargo.toml --features allocation-metrics
PARSE_IT_LEX_CASES=80 cargo run --release --locked --manifest-path benchmarks/lexer/Cargo.toml
PARSE_IT_BENCH_CASES=60 cargo bench --locked -p parse-it --bench parsing
```

For clean-build timing, fetch the release harness dependencies first. Run
`cargo build --release --offline --locked --jobs 4 --manifest-path
benchmarks/release/Cargo.toml --no-default-features --features v04 --target-dir
<new-directory>`. Select each of `v03`, `v04`, `pest-engine`, `chumsky-engine`
and `manual` in a new directory. The measurements characterize these
grammars and this host. In particular, the experimental edit gains depend on
eligibility and on how much of the syntax tree the application visits.

## Maintainer sign-off

- [x] Freeze the public DSL and API.
- [x] Document experimental capabilities and the generated-code protocol.
- [x] Review and verify the key semantic interactions.
- [x] Verify stable and MSRV CI.
- [x] Verify Linux, macOS and Windows core tests.
- [x] Verify invalid grammar and malformed input coverage.
- [x] Build unlocked consumers from unpacked archives.
- [x] Select versions and internal dependency requirements.
- [x] Complete Cargo metadata and archive verification.
- [x] Prepare the crates.io installation documentation.
- [x] Complete 0.3 migration guidance and the 0.4 release notes.
- [x] Measure the release performance baseline and verify the showcase.
- [ ] Review and merge the candidate into `master`.
- [ ] Review and merge the generated Release PR to authorize publication in dependency order.
- [ ] Verify the tags and GitHub releases created by Release-plz.
- [ ] Verify a clean crates.io installation and the live docs.rs pages.

A push on `master` runs the existing Release-plz PR workflow. The configured
`release_always = false` gate gives the Release PR merge control over
publication. A local `release-plz 0.4.3 update` preview from the candidate
identified the three 0.4.0 package versions and generated a dated changelog
entry with the prepared notes. The live Release PR and registry checks belong
to the maintainer sign-off sequence. [Release-plz configuration](https://release-plz.dev/docs/config#the-release_always-field).
