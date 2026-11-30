# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### 0.4.0 highlights

Parse It 0.4 introduces a typed grammar DSL with flat captures, grammar templates
and modules, and outputs that can borrow from their source. It also adds
check-only parsing, transactional parsing state, and lossless syntax trees.

### Migration and compatibility

- `parse` requires complete input. Use `parse_prefix` to accept a prefix.
- The lexer and parser use input sessions, fallible lexing, and outputs that can borrow from the source.
- Sequence captures are flat. Typed terminals capture by default. Lexers default to longest match.
- Template arguments keep their capture shape and lexical scope. A bare literal stays silent in a typed argument. Use `@` to capture it.
- Character syntax sessions share relative subtrees and store stable token identities in consecutive runs. Ordinary token buffers store lexical errors out of line.
- Grammar modules use one scope-aware compiler path. Template inference and all execution modes share typed capture analysis.
- General direct and mutual left recursion share seed growth. `Delimited`, `Terminated`, and `ManyUntil` lower to ordinary grammar operations.
- Ordinary parsing and loop-lowered left recursion support move-only outputs. Eager seed growth uses cloneable outputs, and eligible rules can defer construction to return move-only values.
- Generated syntax entries trace strict recognition and run typed recovery actions when needed.
- The workspace supports Rust 1.87 and verifies it in CI.

### Core capabilities

- Core Grammar capture and execution semantics, grammar templates, value parameters, file fragments, and external parsers.
- Read-only context, transactional construction and recognition state, and a specialized syntax check.
- Direct and mutual left recursion, selective memoization, and grammar lints.
- Labeled diagnostics, bounded repairs, and lossless syntax trees with token dependencies.
- Language examples, independent reference and generated-code differential tests, and parsing benchmarks.
- A shared parser entry protocol and prefix, stream, recovery, and syntax APIs for parameterized and managed rules.
- Native grammar modules and imports, `Item::Output` for templates, and output inference for forwarding rules.
- File modules with `mod name;` and crate-relative `#[path]`, and a shared `with_limits` adapter for generated ordinary entries.
- RFC 8259 JSON and CommonMark fenced-block conformance tests.
- Dense and embedded DFA backends with a Thompson fallback.
- Automatic lexer replay for repeatable actions and one priority lookup per selected dense DFA match.
- A Lua 5.4 source front end, a machine-checked grammar model, and a token-equivalent Logos benchmark.
- CommonMark ATX heading checks and optional Rocq checking from the semantics chapters.

### Correctness

- Erased captures still supply values needed by recognition inside the erased expression.
- The published `left_rec` interface accepts `Memo<Cursor, Option<T>>`.
- Strict choices and bounded repair compose during recursive seed growth.
- Memo hits preserve depth limits, diagnostics, and tracked syntax reads.
- Overlapping fork commits leave each byte of the original source in a lossless tree once.
- Longest-match lexing tabulates failed continuations to avoid rescanning a shared nonaccepting tail.

### Experimental

- `SyntaxSession` can reuse eligible lexer and parser results, share green nodes,
  and preserve source-token identities across edits. Suffix rule relocation is
  available for qualified character streams.
- `defer_actions` enables typed construction plans for eligible rules. The
  `"auto"` setting selects plans for certain seed-growing components.

See the [0.3 to 0.4 migration guide](docs/src/guide/migration.md).

## [0.3.0](https://github.com/Wybxc/parse-it/compare/parse-it-v0.2.0...parse-it-v0.3.0) - 2025-07-18

### Added

- lexer generator

## [0.2.0](https://github.com/Wybxc/parse-it/compare/parse-it-v0.1.0...parse-it-v0.2.0) - 2025-07-14

### Added

- add debug support to parsing context and configuration

## [0.1.0](https://github.com/Wybxc/parse-it/releases/tag/parse-it-v0.1.0) - 2025-02-18

### Added

- first release of the library
