//! Micro-benchmarks, zero-dependency style (std-only timing).
//!
//! Run with: `cargo run --release --example perf`
//!
//! `cargo bench`'s libtest harness and Criterion both pull in extra
//! machinery; for a reference implementation this prints the same
//! numbers with nothing but the stable standard library.

use std::hint::black_box;
use std::time::Instant;

use storestring::{parse, parse_chunks, stringify, stringify_chunks};

fn bench(name: &str, bytes_per_op: usize, iterations: u64, mut work: impl FnMut()) {
    for _ in 0..3 {
        work(); // warm up caches / allocator
    }
    let start = Instant::now();
    for _ in 0..iterations {
        work();
    }
    let elapsed = start.elapsed();
    let secs = elapsed.as_secs_f64();
    let mib = bytes_per_op as f64 * iterations as f64 / (1024.0 * 1024.0);
    println!(
        "{name:<34} {iterations:>8} iters {micros:>10.3} us/op {mib_per_sec:>10.1} MiB/s",
        micros = elapsed.as_micros() as f64 / iterations as f64,
        mib_per_sec = mib / secs,
    );
}

const CHECKPOINT: &str = "\"Agent checkpoint state\"\n\
    MethodContext\n\
      sender: nil\n\
      target: #Target80\n\
      commitments: (Dictionary new\n\
        at: #branch put: 'main';\n\
        at: #tags put: (Set new add: #green; add: #verified; yourself);\n\
        at: #bytes put: #[1 2 255];\n\
        yourself)";

fn large_literal_array(n: usize) -> String {
    let mut s = String::from("#(");
    for i in 0..n {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&i.to_string());
    }
    s.push(')');
    s
}

fn large_dict(n: usize) -> String {
    let mut s = String::from("(Dictionary new");
    for i in 0..n {
        s.push_str(&format!(" at: #k{i} put: {i};"));
    }
    s.push_str(" yourself)");
    s
}

fn chunk_stream(frames: usize) -> String {
    let mut s = String::new();
    for i in 0..frames {
        s.push_str(&format!(
            "!Event seq: {i} kind: #tick!\n#({i} 'payload' #done)!\n"
        ));
    }
    s
}

fn main() {
    let checkpoint_value = parse(CHECKPOINT).expect("checkpoint seed parses");
    let checkpoint_encoded = stringify(&checkpoint_value).unwrap();

    let literal = large_literal_array(10_000);
    let literal_value = parse(&literal).unwrap();

    let dict = large_dict(1_000);
    let dict_value = parse(&dict).unwrap();

    let chunks = chunk_stream(500);
    let chunk_frames = parse_chunks(&chunks).unwrap();

    let literal_encoded_len = stringify(&literal_value).unwrap().len();
    let dict_encoded_len = stringify(&dict_value).unwrap().len();
    let chunks_encoded_len = stringify_chunks(&chunk_frames).unwrap().len();

    bench("parse checkpoint", CHECKPOINT.len(), 20_000, || {
        black_box(parse(black_box(CHECKPOINT)).unwrap());
    });
    bench(
        "stringify checkpoint",
        checkpoint_encoded.len(),
        20_000,
        || {
            black_box(stringify(black_box(&checkpoint_value)).unwrap());
        },
    );
    bench("parse literal #(10k)", literal.len(), 1_000, || {
        black_box(parse(black_box(&literal)).unwrap());
    });
    bench(
        "stringify literal #(10k)",
        literal_encoded_len,
        1_000,
        || {
            black_box(stringify(black_box(&literal_value)).unwrap());
        },
    );
    bench("parse dictionary 1k", dict.len(), 300, || {
        black_box(parse(black_box(&dict)).unwrap());
    });
    bench("stringify dictionary 1k", dict_encoded_len, 300, || {
        black_box(stringify(black_box(&dict_value)).unwrap());
    });
    bench("parse chunks x500", chunks.len(), 1_000, || {
        black_box(parse_chunks(black_box(&chunks)).unwrap());
    });
    bench("stringify chunks x500", chunks_encoded_len, 1_000, || {
        black_box(stringify_chunks(black_box(&chunk_frames)).unwrap());
    });
}
