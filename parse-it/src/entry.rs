//! One execution protocol for ordinary, parameterized, and managed grammar entries.

use crate::{
    effects::Environment, parser::ParsePass, Error, Failure, LexIt, ParseReport, ParserState,
    Prefix, SyntaxTree,
};

/// A grammar rule that runs over an existing lexer session.
///
/// Generated public rules implement this trait with their lexer, environment,
/// and tuple of value arguments. For source-level calls, use the generated
/// convenience methods. Code that accepts several parser flavors can use this
/// trait to run the same grammar entry against an existing session.
pub trait ParseEntry<'src, L: LexIt, E: Environment = (), A = ()> {
    /// The constructed value. It can borrow from the source.
    type Output;

    /// Evaluate the rule within the caller's speculative transaction.
    fn parse_rule(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<Self::Output, Failure>;

    /// Recognize the rule within the caller's speculative transaction.
    fn recognize_rule(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<(), Failure> {
        self.parse_rule(input, arguments).map(|_| ())
    }

    /// Parse one rule and advance the session only on success.
    fn parse_input(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<Self::Output, Error> {
        input.parse_next(|fork| self.parse_rule(fork, arguments))
    }

    /// Parse one rule and return the span consumed within the session.
    fn parse_prefix_input(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<Prefix<Self::Output>, Error> {
        input.prefix_with(|fork| self.parse_rule(fork, arguments))
    }

    /// Parse the remaining stream. Roll back state if the end check fails.
    fn parse_complete_input(
        &self,
        input: &mut ParserState<'src, L, E>,
        arguments: A,
    ) -> Result<Self::Output, Error> {
        input.parse_to_end(|fork| self.parse_rule(fork, arguments))
    }

    /// Check the remaining stream without advancing the input or publishing state.
    fn check_input(&self, input: &ParserState<'src, L, E>, arguments: A) -> Result<(), Error> {
        input.check_to_end(|fork| self.recognize_rule(fork, arguments))
    }

    /// Parse the remaining stream, obtaining arguments for each attempted pass.
    fn recover_input(
        &self,
        input: &mut ParserState<'src, L, E>,
        mut arguments: impl FnMut() -> A,
    ) -> ParseReport<Self::Output> {
        input.recover_to_end(|fork| self.parse_rule(fork, arguments()))
    }

    /// Build a tree using recognition for the strict pass and the rule's
    /// recovery actions for a repair pass when needed.
    fn syntax_input(
        &self,
        input: &ParserState<'src, L, E>,
        mut arguments: impl FnMut() -> A,
    ) -> SyntaxTree<'src> {
        input.syntax_with_passes(|fork, pass| match pass {
            ParsePass::Strict => self.recognize_rule(fork, arguments()),
            ParsePass::Recovering => self.parse_rule(fork, arguments()).map(|_| ()),
        })
    }

    /// Build a tree with a single strict pass using the supplied arguments.
    fn syntax_once_input(&self, input: &ParserState<'src, L, E>, arguments: A) -> SyntaxTree<'src> {
        input.syntax_to_end_once(|fork| self.recognize_rule(fork, arguments))
    }
}

/// A source of rule arguments for entrypoints that can retry after failure.
pub trait ReplayArgument<T> {
    /// Produce an argument for the next attempted parse.
    fn replay(&mut self) -> T;
}

impl<T: Clone> ReplayArgument<T> for T {
    fn replay(&mut self) -> T {
        self.clone()
    }
}

/// An argument supplied by a factory each time the parser runs.
pub struct ArgumentFactory<F>(F);

impl<T, F: FnMut() -> T> ReplayArgument<T> for ArgumentFactory<F> {
    fn replay(&mut self) -> T {
        (self.0)()
    }
}

/// Supply an argument lazily to a retrying entrypoint. Use this for a move-only
/// value or when making a fresh value is preferable to cloning it.
pub fn replay_argument<F>(factory: F) -> ArgumentFactory<F> {
    ArgumentFactory(factory)
}
