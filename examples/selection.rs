#[path = "support/workloads.rs"]
mod workloads;

use shrunk::{Block, Point, BLOCK_RECORD_OVERHEAD, DEFAULT_BLOCK_POINTS};
use std::{hint::black_box, time::Instant};

fn timed(points: &[Point], build: fn(&[Point]) -> Block) -> (u128, Vec<usize>) {
    let mut sizes = Vec::with_capacity(points.len().div_ceil(DEFAULT_BLOCK_POINTS));
    let start = Instant::now();
    for chunk in points.chunks(DEFAULT_BLOCK_POINTS) {
        let block = black_box(build(black_box(chunk)));
        sizes.push(block.payload.len() + BLOCK_RECORD_OVERHEAD);
    }
    (start.elapsed().as_nanos(), sizes)
}

fn main() {
    let n = 65_536;
    println!("workload,blocks,misses,gated_record_bytes,all_record_bytes,saved_bytes,gated_ns_per_pt,all_ns_per_pt");
    for name in workloads::NAMES {
        let points = workloads::generate(name, n);
        let mut gated = Vec::new();
        let mut exhaustive = Vec::new();
        let mut totals = (0, 0, 0, 0);
        for run in 0..7 {
            let ((g, gs), (e, es)) = if run % 2 == 0 {
                (
                    timed(&points, Block::build),
                    timed(&points, Block::build_exhaustive),
                )
            } else {
                let all = timed(&points, Block::build_exhaustive);
                (timed(&points, Block::build), all)
            };
            assert!(gs.iter().zip(&es).all(|(g, e)| e <= g));
            totals = (
                gs.len(),
                gs.iter().zip(&es).filter(|(g, e)| g != e).count(),
                gs.iter().sum::<usize>(),
                es.iter().sum::<usize>(),
            );
            if run > 0 {
                gated.push(g);
                exhaustive.push(e);
            }
        }
        let median = |samples: &mut [u128]| {
            samples.sort_unstable();
            (samples[2] + samples[3]) as f64 / (2 * n) as f64
        };
        let (blocks, misses, gb, eb) = totals;
        println!(
            "{name},{blocks},{misses},{gb},{eb},{},{:.1},{:.1}",
            gb - eb,
            median(&mut gated),
            median(&mut exhaustive)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shrunk::Codec;

    #[test]
    fn exhaustive_matches_smallest_applicable_payload_on_each_block() {
        for name in workloads::NAMES {
            let points = workloads::generate(name, DEFAULT_BLOCK_POINTS + 1);
            for chunk in points.chunks(DEFAULT_BLOCK_POINTS) {
                let expected = Codec::ALL
                    .into_iter()
                    .filter_map(|codec| codec.encode(chunk))
                    .map(|bytes| bytes.len())
                    .min()
                    .unwrap();
                let block = Block::build_exhaustive(chunk);
                assert_eq!(block.payload.len(), expected);
                let payload = block.payload.bytes().unwrap();
                assert_eq!(block.codec.decode(&payload, chunk.len()).unwrap(), chunk);
                assert!(expected <= Block::build(chunk).payload.len());
            }
        }
    }
}
