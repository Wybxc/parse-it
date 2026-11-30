//! Strict nonempty lists of 1–5 ASCII decimal digits separated by commas.

mod engines;
#[cfg(feature = "allocation-metrics")]
mod memory;

#[cfg(feature = "v03")]
extern crate parse_it03 as parse_it;

use std::hint::black_box;
#[cfg(not(feature = "allocation-metrics"))]
use std::time::Instant;

use engines::{Engine, Workload, ENGINES, LEXERS};

fn verify((name, parse): Engine, source: &str, expected: &[u32], invalid: &str) {
    assert_eq!(parse(source).as_deref(), Some(expected), "{name}");
    assert_eq!(
        parse("0,02,99999").as_deref(),
        Some(&[0, 2, 99_999][..]),
        "{name}"
    );
    for source in [
        invalid, "", ",1", "1,", "1, 2", "+1", "123456", "1,٢", "1\n",
    ] {
        assert_eq!(parse(source), None, "{name} accepted {source:?}");
    }
}

#[cfg(not(feature = "allocation-metrics"))]
fn measure<T>((name, parse): Workload<T>, case: &str, source: &str) {
    const REPEATS: usize = 64;
    let mut samples = [0.0; 7];
    for _ in 0..8 {
        black_box(parse(black_box(source)));
    }
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..REPEATS {
            black_box(parse(black_box(source)));
        }
        *sample = start.elapsed().as_secs_f64() / REPEATS as f64;
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    println!(
        "{name:16} {case:10} {:>8.2} MiB/s {:>10.2} us/op  [{:.2}, {:.2}] us/op",
        source.len() as f64 / (1_048_576.0 * median),
        median * 1_000_000.0,
        samples[0] * 1_000_000.0,
        samples[samples.len() - 1] * 1_000_000.0
    );
}

#[cfg(feature = "allocation-metrics")]
fn measure<T>((name, parse): Workload<T>, case: &str, source: &str) {
    let (allocs, peak) = memory::measure(|| {
        black_box(parse(black_box(source)));
    });
    println!("{name:16} {case:10} {allocs:>8} allocations  {peak:>10} peak bytes");
}

fn main() {
    let expected: Vec<_> = (0..4096).map(|item| item * 31 % 100_000).collect();
    let source = expected
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let invalid = source.clone() + ",!";
    println!(
        "{} values, {} bytes; late-error input {} bytes",
        expected.len(),
        source.len(),
        invalid.len()
    );
    for &engine in ENGINES {
        verify(engine, &source, &expected, &invalid);
        measure(engine, "valid", &source);
        measure(engine, "late-error", &invalid);
    }
    let token_count = 2 * expected.len() - 1;
    let sum = expected.into_iter().map(u64::from).sum();
    for &(name, scan) in LEXERS {
        assert_eq!(scan(&source), (token_count, sum), "{name}");
        measure((name, scan), "lexer-only", &source);
    }
}
