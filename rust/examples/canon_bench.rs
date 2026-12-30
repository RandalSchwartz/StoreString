//! Reproducible A/B bench for `CanonRef` ordering costs.
//! Counts allocations (counting global allocator) and reports
//! best-of-5 wall time per op. Run:
//!   cargo run --release --manifest-path rust/Cargo.toml --example canon_bench
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use storestring::{parse, stringify, Value};

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn bench(label: &str, iters: usize, mut f: impl FnMut() -> usize) {
    for _ in 0..3 {
        std::hint::black_box(f());
    }
    let mut best = f64::INFINITY;
    let mut total_allocs = 0usize;
    for _ in 0..5 {
        ALLOCS.store(0, Ordering::Relaxed);
        let t = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(f());
        }
        best = best.min(t.elapsed().as_secs_f64() * 1e6 / iters as f64);
        total_allocs += ALLOCS.load(Ordering::Relaxed);
    }
    println!(
        "{label:<40} {best:>9.2} us/op   {} allocs/op",
        total_allocs / (5 * iters)
    );
}

fn main() {
    // 4000-element Set mixing six Value variants: stringify's
    // duplicate validation inserts every element into a
    // BTreeSet<CanonRef>, so heterogeneous comparisons dominate.
    let mixed = Value::Set(
        (0..4000i64)
            .map(|i| match i % 6 {
                0 => Value::Int(i),
                1 => Value::Symbol(format!("sym{i}")),
                2 => Value::String(format!("str{i}")),
                3 => Value::Float(i as f64 + 0.5),
                4 => Value::Bytes(vec![(i & 0xff) as u8, (i >> 8) as u8, 0xAB]),
                _ => Value::Array(vec![Value::Int(i)]),
            })
            .collect(),
    );
    let symbols = Value::Set(
        (0..4000i64)
            .map(|i| Value::Symbol(format!("sym{i}")))
            .collect(),
    );
    assert!(stringify(&mixed).is_ok() && stringify(&symbols).is_ok());

    bench("stringify mixed-type Set 4000", 50, || {
        stringify(&mixed).map_or(0, |s| s.len())
    });
    bench("stringify symbol-only Set 4000 (control)", 50, || {
        stringify(&symbols).map_or(0, |s| s.len())
    });

    // Parser AVL index path: interleaved-type `add:` sends force
    // heterogeneous CanonRef comparisons on every index lookup.
    let mut input = String::from("Set new");
    for i in 0..1000i64 {
        match i % 3 {
            0 => input.push_str(&format!(" add: {i};")),
            1 => input.push_str(&format!(" add: #sym{i};")),
            _ => input.push_str(&format!(" add: 'str{i}';")),
        }
    }
    input.push_str(" yourself");
    assert!(parse(&input).is_ok());
    bench("parse mixed-type Set adds x1000", 50, || {
        parse(&input).map_or(0, |v| std::mem::size_of_val(&v))
    });

    let mut dict = String::from("Dictionary new");
    for i in 0..1000 {
        dict.push_str(&format!(" at: #key{i} put: {i};"));
    }
    dict.push_str(" yourself");
    bench("parse Dictionary 1k (homogeneous)", 20, || {
        parse(&dict).map_or(0, |v| std::mem::size_of_val(&v))
    });
}
