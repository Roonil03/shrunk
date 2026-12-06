//! Bit-level IO (MSB first, zero-padded trailing byte).

#[derive(Default)]
pub struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    used: u8,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn write_bit(&mut self, bit: bool) {
        self.cur = (self.cur << 1) | bit as u8;
        self.used += 1;
        if self.used == 8 {
            self.buf.push(self.cur);
            (self.cur, self.used) = (0, 0);
        }
    }

    #[inline]
    pub fn write_bits(&mut self, value: u64, n: u32) {
        debug_assert!(n <= 64);
        if n >= 8 {
            let packed = (u128::from(self.cur) << n) | (u128::from(value) & ((1u128 << n) - 1));
            let total = u32::from(self.used) + n;
            self.used = (total % 8) as u8;
            let whole = ((packed >> self.used) as u64).to_be_bytes();
            self.buf
                .extend_from_slice(&whole[8 - (total / 8) as usize..]);
            self.cur = (packed as u8) & ((1 << self.used) - 1);
            return;
        }
        for i in (0..n).rev() {
            self.write_bit((value >> i) & 1 == 1);
        }
    }

    #[inline]
    pub fn write_signed(&mut self, value: i64, n: u32) {
        self.write_bits(value as u64, n);
    }

    pub fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.buf.push(self.cur << (8 - self.used));
        }
        self.buf
    }
}

pub struct BitReader<'a> {
    pub(crate) buf: &'a [u8],
    bit: usize,
    overrun: bool,
}

impl<'a> BitReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            bit: 0,
            overrun: false,
        }
    }

    #[inline]
    pub fn read_bit(&mut self) -> bool {
        let (byte, shift) = (self.bit / 8, 7 - (self.bit % 8));
        self.bit += 1;
        match self.buf.get(byte) {
            Some(&b) => (b >> shift) & 1 == 1,
            None => {
                self.overrun = true;
                false
            }
        }
    }

    #[inline]
    pub fn read_bits(&mut self, n: u32) -> u64 {
        debug_assert!(n <= 64);
        let off = (self.bit % 8) as u32;
        if n >= 8 && n <= 64 - off {
            if let Some(w) = self
                .buf
                .get(self.bit / 8..)
                .and_then(|t| t.first_chunk::<8>())
            {
                self.bit += n as usize;
                return (u64::from_be_bytes(*w) << off) >> (64 - n);
            }
        }
        (0..n).fold(0u64, |v, _| (v << 1) | self.read_bit() as u64)
    }

    #[inline]
    pub fn read_signed(&mut self, n: u32) -> i64 {
        debug_assert!(n > 0 && n <= 64);
        let shift = 64 - n;
        ((self.read_bits(n) << shift) as i64) >> shift
    }

    pub fn overrun(&self) -> bool {
        self.overrun
    }

    pub fn bits_consumed(&self) -> usize {
        self.bit
    }
}

#[cfg(kani)]
#[path = "bits_verification.rs"]
mod verification;
