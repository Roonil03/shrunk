//! Evaluate an absolute error budget of 2^-7 in native series units.
#[path = "support/workloads.rs"]
mod workloads;
use shrunk::{Block, Point, BLOCK_RECORD_OVERHEAD, DEFAULT_BLOCK_POINTS};

fn approximate(value: f64) -> f64 {
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 2047) as i32;
    if exponent == 2047 {
        return value;
    }
    // Each fraction bit at position k weighs 2^(max(exponent,1)-1075+k).
    let clear = (1068 - exponent.max(1)).clamp(0, 52);
    f64::from_bits(bits & !((1_u64 << clear) - 1))
}

fn record_bytes(points: &[Point]) -> usize {
    points
        .chunks(DEFAULT_BLOCK_POINTS)
        .map(|p| Block::build(p).payload.len() + BLOCK_RECORD_OVERHEAD)
        .sum()
}

fn main() {
    println!("workload,exact_record_bytes,approx_record_bytes,changed_points,max_abs_error");
    for name in workloads::NAMES {
        let mut points = workloads::generate(name, 65_536);
        let exact = record_bytes(&points);
        let mut changed = 0;
        let mut max_error = 0.0_f64;
        for p in &mut points {
            let q = approximate(p.value);
            changed += usize::from(q.to_bits() != p.value.to_bits());
            max_error = max_error.max((q - p.value).abs());
            p.value = q;
        }
        assert!(max_error < 1.0 / 128.0);
        println!(
            "{name},{exact},{},{changed},{max_error:.9}",
            record_bytes(&points)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_and_special_values_across_binary64_exponents() {
        for e in 0..2048 {
            for sign in [0, 1_u64 << 63] {
                for fraction in [0, 1, (1 << 51) | 0x1234, (1 << 52) - 1] {
                    let bits = sign | (e << 52) | fraction;
                    let v = f64::from_bits(bits);
                    let q = approximate(v);
                    if e == 2047 || v == 0.0 {
                        assert_eq!(q.to_bits(), bits);
                    } else {
                        assert!((q - v).abs() < 1.0 / 128.0);
                        assert_eq!(q.is_sign_negative(), v.is_sign_negative());
                        assert_eq!(approximate(q).to_bits(), q.to_bits());
                    }
                }
            }
        }
    }
}
