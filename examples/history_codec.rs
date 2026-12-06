//! Lossless value stream experiments inspired by Chimp and Chimp128.

#[path = "support/codec_lab.rs"]
mod codec_lab;

use codec_lab::Prototype;
use shrunk::bits::{BitReader, BitWriter};
use shrunk::Point;

const HISTORY_SIZE: usize = 128;
const HISTORY_BITS: u32 = 7;
// Matching fourteen low bits pays for a seven-bit reference and a six-bit width.
const KEY_BITS: u32 = 14;
const KEY_COUNT: usize = 1 << KEY_BITS;
const LEADING: [u32; 8] = [0, 8, 12, 16, 18, 20, 22, 24];

fn main() -> Result<(), String> {
    codec_lab::run(&[
        Prototype {
            name: "bucket-xor",
            encode_values: encode_values::<false>,
            decode_values: decode_values::<false>,
        },
        Prototype {
            name: "history-xor-128",
            encode_values: encode_values::<true>,
            decode_values: decode_values::<true>,
        },
    ])
}

struct History {
    values: [u64; HISTORY_SIZE],
    // Zero denotes an absent key. Otherwise this stores the newest ring slot plus one.
    newest: [u8; KEY_COUNT],
}

impl History {
    fn new() -> Self {
        Self {
            values: [0; HISTORY_SIZE],
            newest: [0; KEY_COUNT],
        }
    }

    fn key(value: u64) -> usize {
        value as usize & (KEY_COUNT - 1)
    }

    fn record(&mut self, index: usize, value: u64) {
        let slot = index % HISTORY_SIZE;
        let entry = (slot + 1) as u8;
        if index >= HISTORY_SIZE {
            let evicted = &mut self.newest[Self::key(self.values[slot])];
            if *evicted == entry {
                *evicted = 0;
            }
        }
        self.values[slot] = value;
        self.newest[Self::key(value)] = entry;
    }

    fn reference(&self, index: usize, value: u64) -> Option<(usize, u64)> {
        let slot = usize::from(self.newest[Self::key(value)].checked_sub(1)?);
        let cursor = index % HISTORY_SIZE;
        let distance = if slot < cursor {
            cursor - slot
        } else {
            HISTORY_SIZE + cursor - slot
        };
        (distance > 1).then_some((distance, self.values[slot]))
    }
}

struct Residual {
    bits: u64,
    bucket: usize,
    trailing: u32,
}

impl Residual {
    fn new(bits: u64) -> Self {
        debug_assert_ne!(bits, 0);
        let leading = bits.leading_zeros();
        let bucket = LEADING.partition_point(|&bucket| bucket <= leading) - 1;
        Self {
            bits,
            bucket,
            trailing: bits.trailing_zeros(),
        }
    }

    fn width(&self) -> u32 {
        64 - LEADING[self.bucket]
    }

    fn write_trimmed(&self, writer: &mut BitWriter) {
        let width = self.width() - self.trailing;
        writer.write_bits(((self.bucket as u64) << 6) | u64::from(width - 1), 9);
        writer.write_bits(self.bits >> self.trailing, width);
    }
}

fn encode_values<const HISTORY: bool>(points: &[Point], out: &mut Vec<u8>) {
    let Some(first) = points.first() else {
        return;
    };
    let mut previous = first.value.to_bits();
    let mut writer = BitWriter::new();
    writer.write_bits(previous, 64);
    let mut saved_bucket = None;
    let mut history = HISTORY.then(History::new);
    if let Some(history) = &mut history {
        history.record(0, previous);
    }

    for (index, point) in points.iter().enumerate().skip(1) {
        let bits = point.value.to_bits();
        let xor = bits ^ previous;
        if xor == 0 {
            writer.write_bits(0, if HISTORY { 3 } else { 2 });
        } else {
            let adjacent = Residual::new(xor);
            let reuse = saved_bucket == Some(adjacent.bucket);
            let full_cost = 2 + if reuse { 0 } else { 3 } + adjacent.width();
            let trimmed_cost = 11 + adjacent.width() - adjacent.trailing;
            let reference = history
                .as_ref()
                .and_then(|history| history.reference(index, bits))
                .and_then(|(distance, reference)| {
                    let xor = bits ^ reference;
                    let residual = (xor != 0).then(|| Residual::new(xor));
                    let cost = 11 + residual.as_ref().map_or(0, |r| 9 + r.width() - r.trailing);
                    (cost < full_cost.min(trimmed_cost)).then_some((distance, residual))
                });

            if let Some((distance, residual)) = reference {
                writer.write_bits(0b001, 3);
                writer.write_bits((distance - 1) as u64, HISTORY_BITS);
                writer.write_bit(residual.is_some());
                if let Some(residual) = residual {
                    residual.write_trimmed(&mut writer);
                    saved_bucket = Some(residual.bucket);
                }
            } else {
                if trimmed_cost < full_cost {
                    writer.write_bits(0b01, 2);
                    adjacent.write_trimmed(&mut writer);
                } else {
                    if reuse {
                        writer.write_bits(0b10, 2);
                    } else {
                        writer.write_bits(0b11, 2);
                        writer.write_bits(adjacent.bucket as u64, 3);
                    }
                    writer.write_bits(adjacent.bits, adjacent.width());
                }
                saved_bucket = Some(adjacent.bucket);
            }
        }
        if let Some(history) = &mut history {
            history.record(index, bits);
        }
        previous = bits;
    }
    out.extend_from_slice(&writer.finish());
}

fn read_trimmed(
    reader: &mut BitReader<'_>,
    minimum_trailing: u32,
) -> Result<(u64, usize), &'static str> {
    let header = reader.read_bits(9) as u32;
    let bucket = (header >> 6) as usize;
    let width = (header & 63) + 1;
    let trailing = (64 - LEADING[bucket])
        .checked_sub(width)
        .filter(|&trailing| trailing >= minimum_trailing)
        .ok_or("invalid trimmed XOR width")?;
    let significant = reader.read_bits(width);
    if significant & 1 == 0 {
        return Err("invalid trimmed XOR payload");
    }
    Ok((significant << trailing, bucket))
}

fn decode_values<const HISTORY: bool>(
    bytes: &[u8],
    count: usize,
) -> Result<Vec<f64>, &'static str> {
    if count == 0 {
        return if bytes.is_empty() {
            Ok(Vec::new())
        } else {
            Err("unexpected values for empty block")
        };
    }
    if bytes.len() < 8 + (count - 1).div_ceil(4) {
        return Err("truncated value block");
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| "value count exceeds allocation limit")?;
    let mut reader = BitReader::new(bytes);
    let mut previous = reader.read_bits(64);
    values.push(f64::from_bits(previous));
    let mut saved_bucket = None;
    for index in 1..count {
        let bits = match reader.read_bits(2) {
            0b00 if HISTORY && reader.read_bit() => {
                let distance = reader.read_bits(HISTORY_BITS) as usize + 1;
                if distance == 1 || distance > index {
                    return Err("invalid history distance");
                }
                let reference = values[index - distance].to_bits();
                if reader.read_bit() {
                    let (xor, bucket) = read_trimmed(&mut reader, KEY_BITS)?;
                    saved_bucket = Some(bucket);
                    reference ^ xor
                } else {
                    reference
                }
            }
            0b00 => previous,
            0b01 => {
                let (xor, bucket) = read_trimmed(&mut reader, 1)?;
                saved_bucket = Some(bucket);
                previous ^ xor
            }
            tag => {
                let bucket = if tag == 0b11 {
                    reader.read_bits(3) as usize
                } else {
                    saved_bucket.ok_or("missing leading-zero bucket")?
                };
                let xor = reader.read_bits(64 - LEADING[bucket]);
                if xor == 0 {
                    return Err("invalid untrimmed XOR payload");
                }
                saved_bucket = Some(bucket);
                previous ^ xor
            }
        };
        if reader.overrun() {
            return Err("truncated value block");
        }
        values.push(f64::from_bits(bits));
        previous = bits;
    }

    let used_bits = reader.bits_consumed();
    if used_bits.div_ceil(8) != bytes.len() {
        return Err("trailing bytes after last value");
    }
    let pad_bits = (8 - used_bits % 8) % 8;
    if bytes[bytes.len() - 1] & ((1 << pad_bits) - 1) != 0 {
        return Err("nonzero value padding");
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(patterns: impl IntoIterator<Item = u64>) -> Vec<Point> {
        patterns
            .into_iter()
            .map(|bits| Point::new(0, f64::from_bits(bits)))
            .collect()
    }

    fn encode<const HISTORY: bool>(points: &[Point]) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode_values::<HISTORY>(points, &mut bytes);
        bytes
    }

    fn roundtrip<const HISTORY: bool>(points: &[Point]) {
        let bytes = encode::<HISTORY>(points);
        let recovered = decode_values::<HISTORY>(&bytes, points.len()).unwrap();
        assert!(recovered
            .iter()
            .map(|v| v.to_bits())
            .eq(points.iter().map(|p| p.value.to_bits())));
    }

    #[test]
    fn preserves_special_values_and_payload_bits() {
        let specials = [
            0,
            1 << 63,
            1,
            (1 << 63) | 1,
            f64::MIN_POSITIVE.to_bits(),
            f64::MAX.to_bits(),
            f64::INFINITY.to_bits(),
            f64::NEG_INFINITY.to_bits(),
            0x7ff8_0000_0000_0042,
            0xfff8_0000_0000_0043,
            0x7ff0_0000_0000_0001,
            0xfff0_0000_0000_0001,
        ];
        let sample = points(specials.into_iter().cycle().take(3 * HISTORY_SIZE));
        for n in [0, 1, 2, HISTORY_SIZE, sample.len()] {
            roundtrip::<false>(&sample[..n]);
            roundtrip::<true>(&sample[..n]);
        }
    }

    #[test]
    fn ring_eviction_keeps_only_newest_matching_slot() {
        let mut h = History::new();
        h.record(0, 5);
        h.record(1, (1 << KEY_BITS) | 5);
        for i in 2..HISTORY_SIZE {
            h.record(i, 1);
        }
        assert_eq!(
            h.reference(HISTORY_SIZE, 5),
            Some((127, (1 << KEY_BITS) | 5))
        );
        h.record(HISTORY_SIZE, 2);
        assert_eq!(
            h.reference(HISTORY_SIZE + 1, 5),
            Some((128, (1 << KEY_BITS) | 5))
        );
        h.record(HISTORY_SIZE + 1, 2);
        assert_eq!(h.reference(HISTORY_SIZE + 2, 5), None);
    }

    #[test]
    fn long_references_and_extended_xor_are_used() {
        let original = 0x0123_4567_89ab_cdef;
        let unrelated = 0xfedc_ba98_7654_3210;
        let close = original ^ (1 << 21);
        let sample = points([original, unrelated, close, unrelated, original]);
        let adjacent = encode::<false>(&sample);
        let history = encode::<true>(&sample);
        assert!(history.len() < adjacent.len());
        roundtrip::<true>(&sample);

        let sample = points(
            [original]
                .into_iter()
                .chain(std::iter::repeat_n(unrelated, 127))
                .chain([original]),
        );
        let history = encode::<true>(&sample);
        assert_eq!(
            history.len(),
            (64usize + 2 + 3 + 64 + 126 * 3 + 11).div_ceil(8)
        );
        roundtrip::<true>(&sample);
    }

    #[test]
    fn roundtrips_deterministic_bit_patterns_across_ring_wraps() {
        let mut seed = 0x11b4_6def_7a13_8793u64;
        let sample = points((0..1024).map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed & (u64::MAX << (i % 64))
        }));
        roundtrip::<false>(&sample);
        roundtrip::<true>(&sample);
    }

    fn frame(fields: &[(u64, u32)]) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer.write_bits(0, 64);
        for &(value, length) in fields {
            writer.write_bits(value, length);
        }
        writer.finish()
    }

    #[test]
    fn rejects_invalid_references_widths_and_padding() {
        assert!(decode_values::<true>(&frame(&[(0b001, 3), (127, 7), (0, 1)]), 2).is_err());
        assert!(
            decode_values::<true>(&frame(&[(0b000, 3), (0b001, 3), (0, 7), (0, 1)]), 3).is_err()
        );
        assert!(decode_values::<false>(&frame(&[(0b10, 2)]), 2).is_err());
        assert!(decode_values::<false>(&frame(&[(0b01, 2), (7, 3), (63, 6)]), 2).is_err());
        assert!(decode_values::<false>(&frame(&[(0b01, 2), (0, 3), (0, 6), (0, 1)]), 2).is_err());
        assert!(decode_values::<false>(&frame(&[(0b11, 2), (0, 3), (0, 64)]), 2).is_err());
        assert!(decode_values::<false>(&frame(&[(0b00, 2), (1, 1)]), 2).is_err());
        assert!(decode_values::<true>(&[0; 9], 1).is_err());
        assert!(decode_values::<false>(&[0], 0).is_err());
        assert!(decode_values::<true>(&[], usize::MAX).is_err());
    }

    #[test]
    fn rejects_every_byte_truncation() {
        let sample = points([0, u64::MAX, 1, 0, 1 << 63, u64::MAX, 0]);
        let adjacent = encode::<false>(&sample);
        let history = encode::<true>(&sample);
        for byte_count in 0..adjacent.len() {
            assert!(decode_values::<false>(&adjacent[..byte_count], sample.len()).is_err());
        }
        for byte_count in 0..history.len() {
            assert!(decode_values::<true>(&history[..byte_count], sample.len()).is_err());
        }
    }
}
