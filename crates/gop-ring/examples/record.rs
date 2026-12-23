use gop_ring::{now, Info, Writer};
use std::hint::black_box;
fn main() {
    let path = std::env::args_os().nth(1).unwrap();
    let w = Writer::create(path.as_ref(), Info::default()).unwrap();
    for i in 0..100_000 {
        w.record(i, 20, 0, 1)
    }
    for _ in 0..11 {
        let start = now();
        for i in 0..2_000_000 {
            black_box(&w).record(black_box(i), 20, 0, 1)
        }
        println!("{:.4}", (now() - start) as f64 / 2_000_000.);
    }
    std::fs::remove_file(std::path::Path::new(&path).join(&w.name)).unwrap();
}
