use shrunk::bits::{BitReader, BitWriter};
use shrunk::Point;
use std::cmp::Reverse;

const POWERS: [u64; 13] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
];
const MAX_POINTS: usize = u16::MAX as usize;
const SAMPLE_POINTS: usize = 32;
const PLAIN: u8 = 254;
const RAW: u8 = 255;

#[derive(Clone, Copy)]
struct Precision {
    factor: f64,
    guard_bits: i32,
}

impl Precision {
    fn new(power: u64) -> Self {
        Self {
            factor: power as f64,
            guard_bits: (64 - (2 * power - 1).leading_zeros()) as i32,
        }
    }

    fn restore(self, bits: u64) -> f64 {
        (f64::from_bits(bits) * self.factor).round_ties_even() / self.factor
    }

    fn erase(self, bits: u64) -> Option<u64> {
        let biased_exponent = ((bits >> 52) & 0x7ff) as i32;
        if biased_exponent == 0 {
            return None;
        }
        let exponent = biased_exponent - 1023;
        // Clearing k low bits changes magnitude by less than 2^(e-52+k).
        // Keep that step at most half a decimal unit for nearest rounding.
        let clear = (52 - exponent - self.guard_bits).clamp(0, 52) as u32;
        let erased = bits & (u64::MAX << clear);
        (erased != bits && self.restore(erased).to_bits() == bits).then_some(erased)
    }
}

fn sample_precision(points: &[Point]) -> Option<usize> {
    let step = points.len().div_ceil(SAMPLE_POINTS);
    let (index, score) = POWERS
        .iter()
        .enumerate()
        .map(|(index, &power)| {
            let precision = Precision::new(power);
            let score: u32 = points
                .iter()
                .step_by(step)
                .filter_map(|point| {
                    let bits = point.value.to_bits();
                    precision
                        .erase(bits)
                        .map(|erased| erased.trailing_zeros() - bits.trailing_zeros())
                })
                .sum();
            (index, score)
        })
        .max_by_key(|&(index, score)| (score, Reverse(index)))
        .unwrap();
    (score != 0).then_some(index)
}

#[derive(Clone, Copy)]
struct Window {
    leading: u32,
    trailing: u32,
}

impl Window {
    fn from_residual(xor: u64) -> Self {
        Self {
            leading: xor.leading_zeros(),
            trailing: xor.trailing_zeros(),
        }
    }

    fn width(self) -> u32 {
        64 - self.leading - self.trailing
    }

    fn contains(self, tight: Self) -> bool {
        tight.leading >= self.leading && tight.trailing >= self.trailing
    }
}

fn write_xor(writer: &mut BitWriter, residual: u64, window: &mut Option<Window>) {
    writer.write_bit(residual != 0);
    if residual == 0 {
        return;
    }
    let tight = Window::from_residual(residual);
    if let Some(previous) =
        window.filter(|previous| previous.contains(tight) && previous.width() <= tight.width() + 12)
    {
        writer.write_bit(false);
        writer.write_bits(residual >> previous.trailing, previous.width());
    } else {
        writer.write_bit(true);
        writer.write_bits(u64::from(tight.leading), 6);
        writer.write_bits(u64::from(tight.width() - 1), 6);
        writer.write_bits(residual >> tight.trailing, tight.width());
        *window = Some(tight);
    }
}

fn read_xor(reader: &mut BitReader<'_>, window: &mut Option<Window>) -> Result<u64, &'static str> {
    if !reader.read_bit() {
        return Ok(0);
    }
    if !reader.read_bit() {
        let previous = window.ok_or("missing erasure XOR reuse window")?;
        let raw = reader.read_bits(previous.width());
        if raw == 0 {
            return Err("empty erasure XOR reuse window");
        }
        return Ok(raw << previous.trailing);
    }
    let leading = reader.read_bits(6) as u32;
    let width = reader.read_bits(6) as u32 + 1;
    if leading + width > 64 {
        return Err("invalid erasure XOR window width");
    }
    let trailing = 64 - leading - width;
    let raw = reader.read_bits(width);
    if raw & 1 == 0 || raw >> (width - 1) != 1 {
        return Err("noncanonical erasure XOR window");
    }
    *window = Some(Window { leading, trailing });
    Ok(raw << trailing)
}

fn xor_body(points: &[Point], precision: Option<Precision>) -> Vec<u8> {
    let mut writer = BitWriter::new();
    let mut previous = 0;
    let mut window = None;
    for (i, point) in points.iter().enumerate() {
        let original = point.value.to_bits();
        let mut bits = original;
        if let Some(precision) = precision {
            let erased = precision.erase(original);
            writer.write_bit(erased.is_some());
            bits = erased.unwrap_or(original);
        }
        if i == 0 {
            writer.write_bits(bits, 64);
        } else {
            write_xor(&mut writer, bits ^ previous, &mut window);
        }
        previous = bits;
    }
    writer.finish()
}

fn write_best(points: &[Point], out: &mut Vec<u8>, plain: Vec<u8>, precision_index: Option<usize>) {
    if let Some(index) = precision_index {
        let erased = xor_body(points, Some(Precision::new(POWERS[index])));
        if erased.len() < plain.len() && erased.len() < points.len() * 8 {
            out.push(index as u8);
            out.extend_from_slice(&erased);
            return;
        }
    }
    if plain.len() < points.len() * 8 {
        out.push(PLAIN);
        out.extend_from_slice(&plain);
    } else {
        out.push(RAW);
        for point in points {
            out.extend_from_slice(&point.value.to_bits().to_le_bytes());
        }
    }
}

pub fn encode(points: &[Point], out: &mut Vec<u8>) {
    assert!(points.len() <= MAX_POINTS);
    if !points.is_empty() {
        write_best(
            points,
            out,
            xor_body(points, None),
            sample_precision(points),
        );
    }
}

pub fn encode_plain(points: &[Point], out: &mut Vec<u8>) {
    assert!(points.len() <= MAX_POINTS);
    if !points.is_empty() {
        write_best(points, out, xor_body(points, None), None);
    }
}

pub fn decode(bytes: &[u8], count: usize) -> Result<Vec<f64>, &'static str> {
    if count == 0 || count > MAX_POINTS {
        return if count == 0 && bytes.is_empty() {
            Ok(Vec::new())
        } else {
            Err("invalid erasure point count")
        };
    }
    let (&tag, body) = bytes.split_first().ok_or("missing erasure tag")?;
    if tag == RAW {
        if body.len() != count * 8 {
            return Err("invalid raw erasure size");
        }
        return Ok(body
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&bits| f64::from_bits(u64::from_le_bytes(bits)))
            .collect());
    }
    let precision = match tag {
        PLAIN => None,
        index => Some(Precision::new(
            *POWERS.get(index as usize).ok_or("invalid erasure tag")?,
        )),
    };
    let minimum_bits = 64 + count - 1 + count * usize::from(precision.is_some());
    if body.len() < minimum_bits.div_ceil(8) {
        return Err("short erasure body");
    }
    let mut reader = BitReader::new(body);
    let mut values = Vec::with_capacity(count);
    let mut previous = 0;
    let mut window = None;
    for i in 0..count {
        let erased = precision.is_some() && reader.read_bit();
        let bits = if i == 0 {
            reader.read_bits(64)
        } else {
            previous ^ read_xor(&mut reader, &mut window)?
        };
        previous = bits;
        if let Some(precision) = precision.filter(|_| erased) {
            let value = precision.restore(bits);
            if precision.erase(value.to_bits()) != Some(bits) {
                return Err("invalid erasure restoration");
            }
            values.push(value);
        } else {
            values.push(f64::from_bits(bits));
        }
    }
    if reader.overrun() || reader.bits_consumed().div_ceil(8) != body.len() {
        return Err("invalid erasure body size");
    }
    let padding = (8 - reader.bits_consumed() % 8) % 8;
    if reader.read_bits(padding as u32) != 0 {
        return Err("nonzero erasure padding");
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(values: &[f64], encode: fn(&[Point], &mut Vec<u8>)) -> Vec<u8> {
        let points: Vec<_> = values.iter().map(|&v| Point::new(0, v)).collect();
        let mut encoded = Vec::new();
        encode(&points, &mut encoded);
        encoded
    }

    fn assert_bits(values: &[f64], encoded: &[u8]) {
        let original: Vec<_> = values.iter().map(|v| v.to_bits()).collect();
        assert_eq!(
            decode(encoded, values.len())
                .unwrap()
                .into_iter()
                .map(f64::to_bits)
                .collect::<Vec<_>>(),
            original
        );
    }

    #[test]
    fn erases_decimal_bits_and_round_trips_mixed_signs_and_exceptions() {
        let precision = Precision::new(100);
        let bits = 3.17_f64.to_bits();
        let erased = precision.erase(bits).unwrap();
        assert!(erased.trailing_zeros() > 40);
        assert_eq!(precision.restore(erased).to_bits(), bits);
        let mut values: Vec<_> = (-300..300).map(|i| i as f64 / 100.0).collect();
        values[90..99].copy_from_slice(&[
            0.0,
            -0.0,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::from_bits(0x7ff8_0000_0000_0310),
            f64::from_bits(0xfff0_0000_0000_0001),
            f64::MAX,
        ]);
        let erased = frame(&values, encode);
        let plain = frame(&values, encode_plain);
        assert_eq!(erased[0], 2);
        assert!(erased.len() < plain.len());
        assert_bits(&values, &erased);
        assert_bits(&values, &plain);
    }

    #[test]
    fn arbitrary_ieee_bits_and_empty_or_single_blocks_round_trip() {
        let mut state = 0xe6b4_1234_33a0_3e2eu64;
        let values: Vec<_> = (0..1_400)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                f64::from_bits(state)
            })
            .collect();
        let encoded = frame(&values, encode);
        assert_eq!(encoded[0], RAW);
        assert_bits(&values, &encoded);
        assert_bits(&[], &frame(&[], encode));
        assert_bits(&[-0.0], &frame(&[-0.0], encode));
    }

    #[test]
    fn rejects_truncation_invalid_windows_and_impossible_restorations() {
        let values: Vec<_> = (1..75).map(|i| i as f64 / 100.0).collect();
        let encoded = frame(&values, encode);
        assert_eq!(encoded[0], 2);
        for prefix in 0..encoded.len() {
            assert!(decode(&encoded[..prefix], values.len()).is_err());
        }
        assert!(decode(&encoded, 0).is_err());
        assert!(decode(&encoded, MAX_POINTS + 1).is_err());
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(decode(&trailing, values.len()).is_err());
        let mut invalid_tag = encoded;
        invalid_tag[0] = 100;
        assert!(decode(&invalid_tag, values.len()).is_err());

        let mut reused = vec![PLAIN];
        reused.extend_from_slice(&[0; 8]);
        reused.push(0b1000_0000);
        assert_eq!(decode(&reused, 2), Err("missing erasure XOR reuse window"));

        let mut malformed = BitWriter::new();
        malformed.write_bits(0, 64);
        malformed.write_bits(0b11, 2);
        malformed.write_bits(63, 6);
        malformed.write_bits(63, 6);
        let mut malformed_window = vec![PLAIN];
        malformed_window.extend_from_slice(&malformed.finish());
        assert_eq!(
            decode(&malformed_window, 2),
            Err("invalid erasure XOR window width")
        );

        let mut flagged = BitWriter::new();
        flagged.write_bit(true);
        flagged.write_bits(1.0_f64.to_bits(), 64);
        let mut impossible = vec![2];
        impossible.extend_from_slice(&flagged.finish());
        assert_eq!(decode(&impossible, 1), Err("invalid erasure restoration"));

        let mut padding = frame(&[2.0, 2.0], encode_plain);
        *padding.last_mut().unwrap() |= 1;
        assert_eq!(decode(&padding, 2), Err("nonzero erasure padding"));
    }
}
