//! Deterministic synthetic time-series generator.

use crate::Point;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    Cpu,
    Counter,
    Constant,
    Noise,
    Saw,
    Oscillating,
}

impl Pattern {
    pub fn parse(s: &str) -> Option<Pattern> {
        match s {
            "cpu" => Some(Self::Cpu),
            "counter" => Some(Self::Counter),
            "constant" => Some(Self::Constant),
            "noise" => Some(Self::Noise),
            "saw" | "sawtooth" => Some(Self::Saw),
            "oscillating" | "oscillate" => Some(Self::Oscillating),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Counter => "counter",
            Self::Constant => "constant",
            Self::Noise => "noise",
            Self::Saw => "saw",
            Self::Oscillating => "oscillating",
        }
    }
}

pub fn generate(pattern: Pattern, n: usize, start: i64, interval_ms: i64) -> Vec<Point> {
    let mut seed = 0x5EED_1234_ABCD_0001u64;
    let mut rnd = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 11) as f64) / ((1u64 << 53) as f64)
    };
    (0..n)
        .map(|i| {
            let x = i as f64;
            let value = match pattern {
                Pattern::Cpu => {
                    let noise = (rnd() - 0.5) * 3.0;
                    if i % 9973 == 0 {
                        99.0
                    } else {
                        45.0 + 18.0 * (x / 733.0).sin() + 4.0 * (x / 37.0).sin() + noise
                    }
                }
                Pattern::Counter => x * 2.0,
                Pattern::Constant => 42.0,
                Pattern::Noise => rnd() * 100.0,
                Pattern::Saw => (i % 1000) as f64 / 10.0,
                Pattern::Oscillating => {
                    let a = 50.0 + 10.0 * (x / 500.0).sin();
                    if i % 2 == 0 {
                        a
                    } else {
                        -a
                    }
                }
            };
            Point {
                ts: start.wrapping_add((i as i64).wrapping_mul(interval_ms)),
                value,
            }
        })
        .collect()
}
