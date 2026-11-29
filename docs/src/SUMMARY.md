# Summary

- [Introduction](intros.md)

# Learn Parse It

- [Your first parser](getting-started.md)
- [Combining expressions and capturing values](guide/captures.md)
- [From characters to tokens](guide/lexing.md)
- [Recursive grammars and expression trees](guide/expressions.md)
- [Reusable and modular grammars](guide/composition.md)
- [Context, parameters, and state](guide/context-state.md)
- [Reporting and recovering from errors](guide/errors.md)
- [Choosing a parsing entry point](guide/entrypoints.md)

# Work with an existing grammar

- [Updating a syntax tree after an edit](guide/syntax-edits.md)
- [Migrating from 0.3 to 0.4](guide/migration.md)
- [Updating an existing 0.4 grammar](guide/development-migration.md)
- [Examples and validation](guide/validation.md)

# Reference

- [Parser grammar reference](reference/grammar.md)
- [Lexer grammar reference](reference/lexer.md)
- [Runtime API reference](reference/runtime.md)

# Under the hood

- [Parser and capture semantics](semantics/parser.md)
- [Ordered recognition](semantics/recognition.md)
- [Capture shapes and typed arguments](semantics/capture.md)
- [Demand and selected derivations](semantics/derivation.md)
- [Effects and execution modes](semantics/effects.md)
- [Greedy repetition and recursive seed growth](semantics/recursion.md)
- [What can a cache replay?](semantics/memoization.md)
- [Which reads survive a source edit?](semantics/incremental.md)
- [Lexer selection and effects](semantics/lexer.md)

# Essays

- [Parser Calculus: Monads, and more](blog/calculus.md)
