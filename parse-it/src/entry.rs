//! One execution protocol for ordinary, parameterized, and managed grammar entries.

use crate::{
    effects::Environment, parser::ParsePass, Error, Failure, LexIt, ParseIt, ParseReport,
    ParserState, Prefix, ResourceLimits, SyntaxTree,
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

/// An ordinary parser entry configured with resource limits for source-based calls.
#[derive(Clone, Copy)]
pub struct Configured<P> {
    entry: P,
    limits: ResourceLimits,
}

impl<P: ParseIt> Configured<P> {
    pub(crate) fn new(entry: P, limits: ResourceLimits) -> Self {
        Self { entry, limits }
    }

    fn input<'src>(&self, source: &'src str) -> ParserState<'src, P::Lexer> {
        ParserState::with_limits(source, self.limits)
    }
}

impl<'src, P> ParseEntry<'src, P::Lexer> for Configured<P>
where
    P: ParseIt + ParseEntry<'src, P::Lexer>,
{
    type Output = <P as ParseEntry<'src, P::Lexer>>::Output;

    fn parse_rule(
        &self,
        input: &mut ParserState<'src, P::Lexer>,
        (): (),
    ) -> Result<Self::Output, Failure> {
        self.entry.parse_rule(input, ())
    }

    fn recognize_rule(
        &self,
        input: &mut ParserState<'src, P::Lexer>,
        (): (),
    ) -> Result<(), Failure> {
        self.entry.recognize_rule(input, ())
    }
}

impl<P> ParseIt for Configured<P>
where
    P: ParseIt,
    for<'src> P: ParseEntry<'src, P::Lexer>,
{
    type Lexer = P::Lexer;
    type Output<'src> = <P as ParseEntry<'src, P::Lexer>>::Output;

    fn resource_limits(&self) -> ResourceLimits {
        self.limits
    }

    fn parse_stream<'src>(
        &self,
        input: &mut ParserState<'src, Self::Lexer>,
    ) -> Result<Self::Output<'src>, Error> {
        self.entry.parse_input(input, ())
    }

    fn parse<'src>(&self, source: &'src str) -> Result<Self::Output<'src>, Error> {
        self.entry.parse_complete_input(&mut self.input(source), ())
    }

    fn check(&self, source: &str) -> Result<(), Error> {
        self.entry.check_input(&self.input(source), ())
    }

    fn parse_prefix<'src>(&self, source: &'src str) -> Result<Prefix<Self::Output<'src>>, Error> {
        self.entry.parse_prefix_input(&mut self.input(source), ())
    }

    fn parse_recovering<'src>(&self, source: &'src str) -> ParseReport<Self::Output<'src>> {
        self.entry.recover_input(&mut self.input(source), || ())
    }

    fn parse_syntax<'src>(&self, source: &'src str) -> SyntaxTree<'src> {
        self.syntax_in_session(&self.input(source))
    }

    fn syntax_in_session<'src>(&self, input: &ParserState<'src, Self::Lexer>) -> SyntaxTree<'src> {
        self.entry.syntax_input(input, || ())
    }

    fn parse_syntax_once<'src>(&self, source: &'src str) -> SyntaxTree<'src> {
        self.entry.syntax_once_input(&self.input(source), ())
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
