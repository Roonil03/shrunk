use shrunk::gen::{self, Pattern};
use shrunk::Point;

pub const NAMES: [&str; 5] = ["decimal", "counter", "irregular", "oscillating", "noise"];

const START: i64 = 1_700_000_000_000;
const INTERVAL_MS: i64 = 1_000;

pub fn generate(name: &str, count: usize) -> Vec<Point> {
    let pattern = match name {
        "decimal" => return sensor(count, false),
        "counter" => Pattern::Counter,
        "irregular" => return sensor(count, true),
        "oscillating" => Pattern::Oscillating,
        "noise" => Pattern::Noise,
        _ => panic!("unknown workload: {name}"),
    };
    gen::generate(pattern, count, START, INTERVAL_MS)
}

fn sensor(count: usize, irregular: bool) -> Vec<Point> {
    let mut ts = START;
    let mut jitter = 0x5EED_1234_ABCD_0001_u64;
    (0..count)
        .map(|i| {
            // A slowly varying temperature with some variation in the last digit.
            let phase = (i % 1200) as i64;
            let hundredths = 2050 + phase.min(1200 - phase) + (i % 13) as i64;
            let point = Point::new(ts, hundredths as f64 / 100.0);
            if irregular {
                jitter = jitter
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ts += 750 + ((jitter >> 32) % 501) as i64;
                if i % 47 == 46 {
                    ts += 30_000;
                }
            } else {
                ts += INTERVAL_MS;
            }
            point
        })
        .collect()
}
