use shrunk::bits::{BitReader, BitWriter};
use shrunk::Point;

const FACTORS: [f64; 13] = [
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
    10_000_000_000.0,
    100_000_000_000.0,
    1_000_000_000_000.0,
];
const SAMPLE_POINTS: usize = 32;
const MAX_POINTS: usize = u16::MAX as usize;
const RAW: u8 = u8::MAX;
const FRAME_BYTES: usize = 12;
const EXCEPTION_BYTES: usize = 10;
const I64_LIMIT: f64 = 9_223_372_036_854_775_808.0;

// A floating-point result that rounds beyond the signed range is an exception.
// Division is also the decoder operation, so the bit check covers any rounding
// differences at either end of the transform, including the sign of zero.
fn to_integer(value: f64, factor: f64) -> Option<i64> {
    let scaled = (value * factor).round_ties_even();
    if !(-I64_LIMIT..I64_LIMIT).contains(&scaled) {
        return None;
    }
    let integer = scaled as i64;
    ((integer as f64 / factor).to_bits() == value.to_bits()).then_some(integer)
}

struct Frame {
    base: i64,
    max: i64,
    exceptions: usize,
}

impl Frame {
    fn new() -> Self {
        Self {
            base: i64::MAX,
            max: i64::MIN,
            exceptions: 0,
        }
    }

    fn include(&mut self, value: Option<i64>) {
        if let Some(value) = value {
            self.base = self.base.min(value);
            self.max = self.max.max(value);
        } else {
            self.exceptions += 1;
        }
    }

    fn width(&self) -> u32 {
        if self.base > self.max {
            return 0;
        }
        64 - self.max.abs_diff(self.base).leading_zeros()
    }

    fn size(&self, count: usize) -> usize {
        FRAME_BYTES
            + (count * self.width() as usize).div_ceil(8)
            + EXCEPTION_BYTES * self.exceptions
    }
}

fn sample_scale(points: &[Point]) -> usize {
    let step = points.len().div_ceil(SAMPLE_POINTS);
    let sampled = points.len().div_ceil(step);
    (0..FACTORS.len())
        .min_by_key(|&scale| {
            let mut frame = Frame::new();
            for point in points.iter().step_by(step) {
                frame.include(to_integer(point.value, FACTORS[scale]));
            }
            frame.size(sampled)
        })
        .unwrap()
}

pub fn encode(points: &[Point], out: &mut Vec<u8>) {
    assert!(points.len() <= MAX_POINTS);
    if points.is_empty() {
        return;
    }
    let scale = sample_scale(points);
    let mut frame = Frame::new();
    let integers: Vec<_> = points
        .iter()
        .map(|point| {
            let value = to_integer(point.value, FACTORS[scale]);
            frame.include(value);
            value
        })
        .collect();
    if frame.size(points.len()) > points.len() * 8 {
        out.push(RAW);
        for point in points {
            out.extend_from_slice(&point.value.to_bits().to_le_bytes());
        }
        return;
    }

    let width = frame.width();
    out.extend_from_slice(&[scale as u8, width as u8]);
    out.extend_from_slice(&(frame.exceptions as u16).to_le_bytes());
    out.extend_from_slice(&frame.base.to_le_bytes());
    let mut packed = BitWriter::new();
    for integer in &integers {
        let delta = (integer.unwrap_or(frame.base) as u64).wrapping_sub(frame.base as u64);
        packed.write_bits(delta, width);
    }
    out.extend_from_slice(&packed.finish());
    for (index, (point, integer)) in points.iter().zip(integers).enumerate() {
        if integer.is_none() {
            out.extend_from_slice(&(index as u16).to_le_bytes());
            out.extend_from_slice(&point.value.to_bits().to_le_bytes());
        }
    }
}

pub fn decode(bytes: &[u8], count: usize) -> Result<Vec<f64>, &'static str> {
    if count == 0 || count > MAX_POINTS {
        return if count == 0 && bytes.is_empty() {
            Ok(Vec::new())
        } else {
            Err("invalid decimal point count")
        };
    }
    let (&scale, body) = bytes.split_first().ok_or("missing decimal tag")?;
    if scale == RAW {
        if body.len() != count * 8 {
            return Err("invalid raw decimal size");
        }
        return Ok(body
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&bits| f64::from_bits(u64::from_le_bytes(bits)))
            .collect());
    }
    let factor = *FACTORS.get(scale as usize).ok_or("invalid decimal scale")?;
    let header = bytes
        .first_chunk::<FRAME_BYTES>()
        .ok_or("short decimal header")?;
    let width = u32::from(header[1]);
    let exception_count = usize::from(u16::from_le_bytes(header[2..4].try_into().unwrap()));
    let base = i64::from_le_bytes(header[4..].try_into().unwrap());
    if width > 64 || exception_count >= count {
        return Err("invalid decimal frame fields");
    }
    let packed_bits = count * width as usize;
    let packed_end = FRAME_BYTES + packed_bits.div_ceil(8);
    if bytes.len() != packed_end + EXCEPTION_BYTES * exception_count {
        return Err("invalid decimal frame size");
    }

    let packed = &bytes[FRAME_BYTES..packed_end];
    let padding = (8 - packed_bits % 8) % 8;
    if padding != 0 && packed[packed.len() - 1] & ((1u8 << padding) - 1) != 0 {
        return Err("nonzero decimal padding");
    }
    let mut packed = BitReader::new(packed);
    let mut exceptions = bytes[packed_end..]
        .as_chunks::<EXCEPTION_BYTES>()
        .0
        .iter()
        .peekable();
    let max_delta = (i64::MAX as u64).wrapping_sub(base as u64);
    let mut values = Vec::with_capacity(count);
    for index in 0..count {
        let delta = packed.read_bits(width);
        let next_exception = exceptions
            .peek()
            .map(|entry| usize::from(u16::from_le_bytes(entry[..2].try_into().unwrap())));
        if next_exception == Some(index) {
            if delta != 0 {
                return Err("invalid decimal exception placeholder");
            }
            let entry = exceptions.next().unwrap();
            values.push(f64::from_bits(u64::from_le_bytes(
                entry[2..].try_into().unwrap(),
            )));
        } else {
            if delta > max_delta {
                return Err("decimal integer overflow");
            }
            let integer = (base as u64).wrapping_add(delta) as i64;
            values.push(integer as f64 / factor);
        }
    }
    if exceptions.next().is_some() {
        return Err("invalid decimal exception positions");
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(values: &[f64]) -> Vec<u8> {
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
    fn frame_uses_decimal_scale_and_stores_exceptions_verbatim() {
        let mut values: Vec<_> = (0..100).map(|i| (123 - i) as f64 / 100.0).collect();
        let specials = [
            0.0,
            -0.0,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::from_bits(0x7ff8_0000_0000_0310),
            f64::from_bits(0xfff0_0000_0000_0001),
            f64::MAX,
        ];
        values[25..25 + specials.len()].copy_from_slice(&specials);
        let encoded = frame(&values);
        assert_eq!(encoded[0], 2);
        assert_eq!(u16::from_le_bytes(encoded[2..4].try_into().unwrap()), 8);
        assert_bits(&values, &encoded);
    }

    #[test]
    fn arbitrary_ieee_bits_and_signed_integer_limit_round_trip() {
        let mut state = 0xe6b4_1234_33a0_3e2eu64;
        let values: Vec<_> = (0..1_400)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                f64::from_bits(state)
            })
            .collect();
        let encoded = frame(&values);
        assert_eq!(encoded[0], RAW);
        assert_bits(&values, &encoded);
        assert_eq!(to_integer(-I64_LIMIT, 1.0), Some(i64::MIN));
        assert_eq!(to_integer(I64_LIMIT, 1.0), None);
        let values = vec![-I64_LIMIT; 65];
        assert_bits(&values, &frame(&values));
        assert_bits(&[], &frame(&[]));
        assert_bits(&[1.2], &frame(&[1.2]));
    }

    #[test]
    fn rejects_truncation_trailing_bytes_and_corrupt_frame_fields() {
        let mut values = vec![10.25; 51];
        values[0] = 10.24;
        values[20] = -0.0;
        values[30] = f64::INFINITY;
        let encoded = frame(&values);
        assert_eq!(&encoded[..4], &[2, 1, 2, 0]);
        for prefix in 0..encoded.len() {
            assert!(decode(&encoded[..prefix], values.len()).is_err());
        }
        assert!(decode(&encoded, 0).is_err());
        assert!(decode(&encoded, MAX_POINTS + 1).is_err());
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(decode(&trailing, values.len()).is_err());

        let exceptions = FRAME_BYTES + values.len().div_ceil(8);
        for (offset, byte) in [
            (0, 99),
            (1, 65),
            (2, 51),
            (exceptions - 1, 1),
            (exceptions, 200),
            (exceptions + EXCEPTION_BYTES, 20),
        ] {
            let mut corrupt = encoded.clone();
            corrupt[offset] = byte;
            assert!(decode(&corrupt, values.len()).is_err(), "byte {offset}");
        }
        let mut overflow = encoded.clone();
        overflow[4..12].copy_from_slice(&i64::MAX.to_le_bytes());
        assert_eq!(
            decode(&overflow, values.len()),
            Err("decimal integer overflow")
        );

        let mut placeholder = encoded;
        placeholder[FRAME_BYTES + 2] |= 1 << 3;
        assert_eq!(
            decode(&placeholder, values.len()),
            Err("invalid decimal exception placeholder")
        );
    }
}
