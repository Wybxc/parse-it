use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

use parse_it::{
    parse_it, LexIt, LexerState, ParseIt, Span, SyntaxElement, SyntaxSession, SyntaxTree,
};

#[allow(dead_code)]
#[path = "../examples/json.rs"]
mod json;

struct CountingAllocator;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

// The counters observe allocations without changing their layouts or lifetimes.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller supplies a valid layout for the allocator.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            ALLOCATIONS.fetch_add(1, Relaxed);
            let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(live, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: The pointer and layout come from the system allocator above.
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainValue(Option<Box<ChainValue>>);

macro_rules! mutual {
    ($module:ident, $deferred:literal) => {
        parse_it! {
            #[parser]
            #[parse_it(defer_actions = $deferred)]
            mod $module {
                use super::ChainValue;
                type Lexer = parse_it::CharLexer;
                pub A -> ChainValue {
                    prior:B 'a' => ChainValue(Some(Box::new(prior))),
                    'x' => ChainValue(None),
                }
                B -> ChainValue {
                    prior:A 'b' => ChainValue(Some(Box::new(prior))),
                    'y' => ChainValue(None),
                }
                pub Dependent -> Vec<parse_it::Spanned<String>> {
                    count:Length ':' values:Batch(count) '!' => values,
                    count:Length ':' values:Batch(count) '?' => values,
                }
                Length -> usize { Lexeme<'1' '0' '2' '4'> => 1024, }
                Batch(count: usize) -> Vec<parse_it::Spanned<String>> {
                    Spanned<Word>{count} => self,
                }
                Word -> String { 'a' => "word".to_owned(), }
            }
        }
    };
}

mutual!(eager, false);
mutual!(deferred, true);

parse_it! {
    #[lexer]
    mod adversarial {
        pub Tokens -> bool {
            r"a*b" => true,
            "a" => false,
        }
    }

    #[parser]
    mod grammars {
        type Lexer = parse_it::CharLexer;

        pub Chain -> usize {
            lhs:Chain '+' 'a' => lhs + 1,
            'a' => 1,
        }

        pub SeededChain -> usize {
            empty lhs:SeededChain '+' 'a' => lhs + 1,
            'a' => 1,
        }

        pub Backtrack -> () {
            Probe 'c' => (),
            Probe 'd' => (),
            Probe 'e' => (),
            Probe 'f' => (),
            Probe 'g' => (),
            Probe 'h' => (),
        }

        Probe -> () { 'a'+ 'b' => (), }

        pub Nested -> () {
            '(' Nested ')' => (),
            'a' => (),
        }

        pub Borrowed -> Vec<&'src str> {
            Separated<Lexeme<'a'+>, ','> => self,
        }

        pub Damaged -> Vec<bool> { Statement* => self, }

        pub Editor -> () { Character* => (), }
        Character -> () { ['a' | 'é'] => (), }

        #[recover(until(';'), with = false)]
        Statement -> bool { 'a' '=' 'b' ';' => true, }
    }
}

fn scan_adversarial(source: &str) -> usize {
    let mut input = LexerState::new(source);
    let mut lexer = adversarial::Tokens::new();
    let mut tokens = 0;
    while let Some(long) = lexer.try_next(&mut input).unwrap() {
        assert!(!long);
        tokens += 1;
    }
    tokens
}

fn measure<T>(name: &str, count: usize, mut parse: impl FnMut() -> T) {
    for _ in 0..3 {
        black_box(parse());
    }

    let before = LIVE.load(Relaxed);
    let allocations = ALLOCATIONS.load(Relaxed);
    PEAK.store(before, Relaxed);
    let start = Instant::now();
    for _ in 0..count {
        black_box(parse());
    }
    let elapsed = start.elapsed();
    let allocations = ALLOCATIONS.load(Relaxed) - allocations;
    let peak = PEAK.load(Relaxed).saturating_sub(before);
    println!(
        "{name:22} {:>10.3} ms/op  {:>9.0} alloc/op  {:>10} peak bytes",
        elapsed.as_secs_f64() * 1_000.0 / count as f64,
        allocations as f64 / count as f64,
        peak
    );
}

fn walk_syntax(tree: &SyntaxTree<'_>) -> (usize, usize, usize) {
    let mut pending = vec![tree.root().as_ref()];
    let mut rules = 0;
    let mut tokens = 0;
    let mut covered = 0;
    while let Some(node) = pending.pop() {
        rules += 1;
        for child in node.children() {
            match child {
                SyntaxElement::Node(node) => pending.push(node),
                SyntaxElement::Token(token) => {
                    tokens += 1;
                    covered += token.span.end - token.span.start;
                }
                SyntaxElement::Error(_) => {}
            }
        }
    }
    (rules, tokens, covered)
}

fn main() {
    if cfg!(debug_assertions) {
        return;
    }
    let count = std::env::var("PARSE_IT_BENCH_CASES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(8);
    let document = format!(
        "[{}]",
        [r#"{"name":"Alice","id":123,"valid":true}"#; 1024].join(",")
    );
    let json = json::parser();
    let chain = "a+".repeat(99_999) + "a";
    let seeded_chain = "a+".repeat(1_023) + "a";
    let backtrack = "a".repeat(8_192);
    let nested = "(".repeat(60) + "a" + &")".repeat(60);
    let text = ["aaaaaaaaaaaaaaaa"; 4_096].join(",");
    let damaged = "a=b; a=?;".replace(' ', "").repeat(300);
    let mutual_source = "x".to_owned() + &"ba".repeat(150);
    let eager = eager::A::default();
    let deferred = deferred::A::default();
    assert_eq!(
        eager.parse(&mutual_source).unwrap(),
        deferred.parse(&mutual_source).unwrap()
    );
    measure("mutual/eager values", count, || {
        eager.parse(black_box(&mutual_source)).unwrap()
    });
    measure("mutual/deferred tree", count, || {
        deferred.parse(black_box(&mutual_source)).unwrap()
    });

    let dependent = "1024:".to_owned() + &"a".repeat(1024) + "?";
    let eager = eager::Dependent::default();
    let deferred = deferred::Dependent::default();
    assert_eq!(
        eager.parse(&dependent).unwrap(),
        deferred.parse(&dependent).unwrap()
    );
    measure("dependent/eager", count, || {
        eager.parse(black_box(&dependent)).unwrap()
    });
    measure("dependent/deferred", count, || {
        deferred.parse(black_box(&dependent)).unwrap()
    });

    let parser = grammars::Editor::default();
    let before = "a".repeat(4096);
    let after = "é".to_owned() + &before;
    let replacement = |current: &str| {
        if current == before {
            (after.as_str(), Span::empty(0))
        } else {
            (before.as_str(), Span { start: 0, end: 2 })
        }
    };
    let mut session = SyntaxSession::new(parser);
    let mut relocated = session.parse(&before);
    let mut fresh = parser.parse_syntax(&before);
    measure("syntax/full", count, || {
        parser.parse_syntax(black_box(&after))
    });
    measure("syntax/fresh edit", count, || {
        let (next, replaced) = replacement(fresh.source());
        fresh = fresh
            .reparse_with(black_box(next), replaced, |source| {
                parser.parse_syntax(source)
            })
            .unwrap();
    });
    measure("syntax/relocated edit", count, || {
        let (next, replaced) = replacement(relocated.source());
        relocated = session
            .reparse(&relocated, black_box(next), replaced)
            .unwrap();
        session.reuse()
    });
    assert_eq!(relocated.root(), fresh.root());

    // Start new histories before measuring edits whose result is fully visited.
    let mut session = SyntaxSession::new(parser);
    let mut relocated = session.parse(&before);
    let mut fresh = parser.parse_syntax(&before);
    measure("syntax/full + walk", count, || {
        walk_syntax(&parser.parse_syntax(black_box(&after)))
    });
    measure("syntax/fresh edit + walk", count, || {
        let (next, replaced) = replacement(fresh.source());
        fresh = fresh
            .reparse_with(black_box(next), replaced, |source| {
                parser.parse_syntax(source)
            })
            .unwrap();
        walk_syntax(&fresh)
    });
    measure("syntax/reloc edit + walk", count, || {
        let (next, replaced) = replacement(relocated.source());
        relocated = session
            .reparse(&relocated, black_box(next), replaced)
            .unwrap();
        walk_syntax(&relocated)
    });
    assert_eq!(relocated.root(), fresh.root());
    assert_eq!(relocated.diagnostics(), fresh.diagnostics());
    assert_eq!(walk_syntax(&relocated), walk_syntax(&fresh));

    measure("json/parse", count, || {
        json.parse(black_box(&document)).unwrap()
    });
    measure("json/check", count, || {
        json.check(black_box(&document)).unwrap()
    });
    measure("operator chain", count, || {
        grammars::Chain::default().parse(black_box(&chain)).unwrap()
    });
    measure("singleton seed loop", count, || {
        let length = grammars::SeededChain::default()
            .parse(black_box(&seeded_chain))
            .unwrap();
        assert_eq!(length, 1_024);
        length
    });
    measure("cached mismatch", count, || {
        grammars::Backtrack::default()
            .parse(black_box(&backtrack))
            .unwrap_err()
    });
    measure("deep nesting", count, || {
        grammars::Nested::default()
            .parse(black_box(&nested))
            .unwrap()
    });
    measure("borrowed output", count, || {
        grammars::Borrowed::default()
            .parse(black_box(&text))
            .unwrap()
    });
    measure("damaged input", count, || {
        let report = grammars::Damaged::default().parse_recovering(black_box(&damaged));
        assert_eq!(report.errors.len(), 300);
        report
    });
    for size in [1024, 2048, 4096] {
        let source = "a".repeat(size);
        measure(&format!("lexer/dead tail {size}"), count, || {
            let tokens = scan_adversarial(black_box(&source));
            assert_eq!(tokens, size);
        });
    }
}
