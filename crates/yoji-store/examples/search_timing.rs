//! Measures search times on a real store. Prints only hit counts and times.
//!
//!   cargo run --release -p yoji-store --example search_timing -- <data dir> <query>...

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("data dir");
    let store = yoji_store::Store::open(std::path::Path::new(&dir)).expect("open store");
    for q in args {
        let parsed = yoji_search::parse(&q, yoji_store::now(), 8 * 3600);
        let t = Instant::now();
        let hits = store.search(&parsed, 500).expect("search");
        println!("{q:>24}  {:>4} hits  {:>6.1} ms", hits.len(), t.elapsed().as_secs_f64() * 1000.0);
    }
}
