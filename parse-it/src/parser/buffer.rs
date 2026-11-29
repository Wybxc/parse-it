use crate::{lexer::Span, LexError, LexErrorKind, LexIt, LexerState};

pub(super) enum Entry<T> {
    Token {
        value: T,
        span: Span,
    },
    Error {
        error: Box<LexError>,
        resume: Option<usize>,
    },
    End(usize),
}

/// A single lexer feeds all parser forks. A fork stores only its next index.
pub(super) struct TokenBuffer<'src, L: LexIt> {
    lexer: L,
    input: LexerState<'src>,
    entries: Vec<Entry<L::Token<'src>>>,
    virtual_run: usize,
    end_pending: bool,
    max_virtual: usize,
    next_repair: usize,
    inspections: Vec<usize>,
}

impl<'src, L: LexIt> TokenBuffer<'src, L> {
    pub(super) fn new(input: LexerState<'src>, max_virtual: usize) -> Self {
        Self {
            lexer: L::new(),
            input,
            entries: Vec::new(),
            virtual_run: 0,
            end_pending: false,
            max_virtual,
            next_repair: 0,
            inspections: Vec::new(),
        }
    }

    pub(super) fn source(&self) -> &'src str {
        self.input.source()
    }

    pub(super) fn start_inspection(&mut self, index: usize) {
        self.inspections.push(index);
    }

    pub(super) fn current_inspection(&self) -> Option<usize> {
        self.inspections.last().copied()
    }

    pub(super) fn finish_inspection(&mut self) -> usize {
        let end = self.inspections.pop().expect("a rule inspection is open");
        self.extend_inspection(end);
        end
    }

    pub(super) fn extend_inspection(&mut self, end: usize) {
        if let Some(current) = self.inspections.last_mut() {
            *current = (*current).max(end);
        }
    }

    pub(super) fn next_repair_id(&mut self) -> usize {
        self.next_repair += 1;
        self.next_repair
    }

    pub(super) fn at(&mut self, index: usize) -> &Entry<L::Token<'src>> {
        self.extend_inspection(index + 1);
        self.fill_to(index);
        &self.entries[index]
    }

    pub(super) fn fill_to(&mut self, index: usize) {
        while index >= self.entries.len() {
            self.input.begin_event();
            let entry = self.read();
            if matches!(entry, Entry::End(_)) {
                // Include the EOF decision even when the lexer returns EOF directly.
                self.input.is_empty();
            }
            self.input.finish_event();
            self.entries.push(entry);
        }
    }

    pub(super) fn syntax_cache(&self) -> Option<super::incremental::SharedCache> {
        self.input.syntax_cache()
    }

    pub(super) fn span(&self, first: usize, end: usize) -> Option<Span> {
        if first == end {
            return None;
        }
        let start = match &self.entries[first] {
            Entry::Token { span, .. } => span.start,
            Entry::Error { error, .. } => error.span.start,
            Entry::End(offset) => *offset,
        };
        let end = match &self.entries[end - 1] {
            Entry::Token { span, .. } => span.end,
            Entry::Error { error, resume } => resume.unwrap_or(error.span.end),
            Entry::End(offset) => *offset,
        };
        Some(Span { start, end })
    }

    fn read(&mut self) -> Entry<L::Token<'src>> {
        if self.end_pending {
            return Entry::End(self.input.offset());
        }

        let before = self.input.offset();
        match self.lexer.try_next(&mut self.input) {
            Ok(Some(value)) => {
                let end = self.input.offset();
                let span = if end == before {
                    self.virtual_run += 1;
                    if self.virtual_run > self.max_virtual {
                        self.end_pending = true;
                        return Entry::Error {
                            error: Box::new(
                                LexError::new(LexErrorKind::NoProgress, Span::empty(end))
                                    .with_message("too many virtual tokens at one source position"),
                            ),
                            resume: None,
                        };
                    }
                    Span::empty(end)
                } else if end > before {
                    self.virtual_run = 0;
                    self.input.span()
                } else {
                    self.end_pending = true;
                    return Entry::Error {
                        error: Box::new(
                            LexError::new(LexErrorKind::NoProgress, Span::empty(before))
                                .with_message("the lexer rewound its input"),
                        ),
                        resume: None,
                    };
                };
                Entry::Token { value, span }
            }
            Ok(None) => Entry::End(self.input.offset()),
            Err(mut error) => {
                if error.span.start < before
                    || self
                        .input
                        .source()
                        .get(error.span.start..error.span.end)
                        .is_none()
                {
                    error.span = Span {
                        start: before,
                        end: self.input.offset().max(before),
                    };
                }
                let resume = if error.is_recoverable() {
                    // A lexer may already be positioned after its invalid token.
                    if self.input.offset() <= error.span.start || self.input.offset() <= before {
                        self.input.bump();
                    }
                    self.virtual_run = 0;
                    self.end_pending = self.input.offset() <= before;
                    Some(self.input.offset())
                } else {
                    self.end_pending = true;
                    None
                };
                Entry::Error {
                    error: Box::new(error),
                    resume,
                }
            }
        }
    }
}
