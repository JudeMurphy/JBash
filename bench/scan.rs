#[path = "../vendor/brush-core/src/literal.rs"]
mod scan;

use std::{hint::black_box, time::Instant};

fn main() {
    for n in [8, 32, 64, 256, 4096] {
        let data = vec![b'x'; n];
        let count = 8_000_000 / n;
        let mut timings = [vec![], vec![]];
        for round in 0..21 {
            for index in [round % 2, 1 - round % 2] {
                let scan = [scan::scalar, scan::literal][index];
                let start = Instant::now();
                for _ in 0..count {
                    black_box(scan(black_box(&data)));
                }
                timings[index].push(start.elapsed().as_nanos() as f64 / count as f64);
            }
        }
        print!("{n} bytes");
        for samples in &mut timings {
            samples.sort_by(f64::total_cmp);
            print!("  {:.2}/{:.2} ns", samples[10], samples[19]);
        }
        println!();
    }
}
