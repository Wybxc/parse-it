# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- `parse` requires complete input. Use `parse_prefix` to accept a prefix.
- The lexer and parser use input sessions, fallible lexing, and outputs that can borrow from the source.
- Sequence captures are flat. Typed terminals capture by default. Lexers default to longest match.
- Standard parsing requires no cloned output. General seed-growing rules continue to use cloneable values.
- Generated syntax entries trace strict recognition and run typed recovery actions when needed.
- The workspace supports Rust 1.87 and verifies it in CI.

### Added

- Core Grammar capture and execution semantics, grammar templates, value parameters, file fragments, and external parsers.
- Read-only context, transactional construction and recognition state, and a specialized syntax check.
- Direct and mutual left recursion, selective memoization, and grammar lints.
- Labeled diagnostics, bounded repairs, and lossless syntax trees with token dependencies.
- Language examples, independent reference and generated-code differential tests, and parsing benchmarks.
- A shared parser entry protocol and prefix, stream, recovery, and syntax APIs for parameterized and managed rules.
- Grammar namespaces and imports, associated output projections, and inferred capture shapes for templates.
- Edit-aware syntax trees with stable source-token identities and green node sharing.
- RFC 8259 JSON and CommonMark fenced-block conformance tests.

- Native grammar modules and imports, `Item::Output`, and inferred outputs for forwarding rules.
- Dense and embedded DFA backends with a Thompson fallback.
- Prefix computation replay for edited syntax sessions and opt-in deferred AST construction.
- A Lua 5.4 source front end, a machine-checked grammar model, and a token-equivalent Logos benchmark.

### Fixed

- Strict choices and bounded repair compose during recursive seed growth.
- Memo hits preserve depth limits, diagnostics, and tracked syntax reads.
- Overlapping fork commits leave each byte of the original source in a lossless tree once.
- Longest-match lexing tabulates failed continuations to avoid rescanning a shared nonaccepting tail.

Migration details are in the [0.4 guide](docs/src/guide/migration.md) and the [development update](docs/src/guide/development-migration.md).

## [0.3.0](https://github.com/Wybxc/parse-it/compare/parse-it-v0.2.0...parse-it-v0.3.0) - 2025-07-18

### Added

- lexer generator

## [0.2.0](https://github.com/Wybxc/parse-it/compare/parse-it-v0.1.0...parse-it-v0.2.0) - 2025-07-14

### Added

- add debug support to parsing context and configuration

## [0.1.0](https://github.com/Wybxc/parse-it/releases/tag/parse-it-v0.1.0) - 2025-02-18

### Added

- first release of the library
