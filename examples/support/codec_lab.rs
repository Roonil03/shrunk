#[path = "workloads.rs"]
mod workloads;

use shrunk::codec::research::{decode_timestamps, encode_timestamps};
use shrunk::{Block, Codec, Point};
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

type EncodeValues = fn(&[Point], &mut Vec<u8>);
type DecodeValues = fn(&[u8], usize) -> Result<Vec<f64>, &'static str>;

pub struct Prototype {
    pub name: &'static str,
    pub encode_values: EncodeValues,
    pub decode_values: DecodeValues,
}

impl Prototype {
    fn encode(&self, points: &[Point]) -> Vec<u8> {
        let mut out = Vec::new();
        encode_timestamps(points, &mut out);
        (self.encode_values)(points, &mut out);
        out
    }

    fn decode(&self, bytes: &[u8], count: usize) -> Result<Vec<Point>, String> {
        let (timestamps, payload) = decode_timestamps(bytes, count)?;
        let values = (self.decode_values)(payload, count)?;
        if values.len() != count {
            return Err(format!(
                "{} returned {} values for {count} points",
                self.name,
                values.len()
            ));
        }
        Ok(timestamps
            .into_iter()
            .zip(values)
            .map(|(ts, value)| Point::new(ts, value))
            .collect())
    }
}

struct Options {
    points: usize,
    block_size: usize,
    repeats: usize,
    csv: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self, String> {
        let mut options = Self {
            points: 100_000,
            block_size: 1024,
            repeats: 3,
            csv: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let arg = args
                .next()
                .ok_or_else(|| format!("missing argument for {flag}"))?;
            let positive_integer = || {
                arg.parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("{flag} requires a positive integer"))
            };
            match flag.as_str() {
                "--points" => options.points = positive_integer()?,
                "--block-size" => options.block_size = positive_integer()?,
                "--repeats" => options.repeats = positive_integer()?,
                "--csv" => options.csv = Some(PathBuf::from(arg)),
                _ => return Err(format!("unknown argument {flag}")),
            }
        }
        if options.block_size > usize::from(u16::MAX) {
            return Err(format!("--block-size must be at most {}", u16::MAX));
        }
        Ok(options)
    }
}

fn read_csv(path: &Path) -> Result<Vec<Point>, String> {
    let csv =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let points: Vec<_> = csv
        .lines()
        .enumerate()
        .map(|(line, row)| {
            let invalid = || {
                format!(
                    "{}: invalid timestamp,value at row {}",
                    path.display(),
                    line + 1
                )
            };
            let (ts, value) = row.split_once(',').ok_or_else(invalid)?;
            Ok(Point::new(
                ts.parse().map_err(|_| invalid())?,
                value.parse().map_err(|_| invalid())?,
            ))
        })
        .collect::<Result<_, String>>()?;
    if points.is_empty() || points.windows(2).any(|pair| pair[0].ts >= pair[1].ts) {
        return Err(format!(
            "{}: expected a nonempty series with strictly increasing timestamps",
            path.display()
        ));
    }
    Ok(points)
}

pub fn run(prototypes: &[Prototype]) -> Result<(), String> {
    let options = Options::parse()?;
    let csv = options.csv.as_deref().map(read_csv).transpose()?;
    println!(
        "workload\tcodec\tpoints\tblock_size\tbytes\tbits/point\tencode_ns/point\tdecode_ns/point"
    );
    for name in workloads::NAMES {
        measure(
            name,
            &workloads::generate(name, options.points),
            &options,
            prototypes,
        )?;
    }
    if let Some(points) = csv {
        measure("csv", &points, &options, prototypes)?;
    }
    Ok(())
}

fn measure(
    name: &str,
    points: &[Point],
    options: &Options,
    prototypes: &[Prototype],
) -> Result<(), String> {
    let series = Series {
        name,
        points,
        options,
    };
    for codec in Codec::ALL {
        series.measure_codec(
            codec.name(),
            |points| codec.encode(points),
            Vec::len,
            |bytes, count| codec.decode(bytes, count),
        )?;
    }
    series.measure_codec(
        "selected",
        |points| Some(Block::build(points)),
        |block| block.payload.len(),
        |block, _| block.decode(),
    )?;
    for prototype in prototypes {
        series.measure_codec(
            prototype.name,
            |points| Some(prototype.encode(points)),
            Vec::len,
            |bytes, count| prototype.decode(bytes, count),
        )?;
    }
    Ok(())
}

struct Series<'a> {
    name: &'a str,
    points: &'a [Point],
    options: &'a Options,
}

impl Series<'_> {
    fn measure_codec<T>(
        &self,
        name: &str,
        encode: impl Fn(&[Point]) -> Option<T>,
        size: impl Fn(&T) -> usize,
        decode: impl Fn(&T, usize) -> Result<Vec<Point>, String>,
    ) -> Result<(), String> {
        let block_size = self.options.block_size;
        let blocks = || self.points.chunks(block_size);
        let mut total_bytes = 0;
        for block in blocks() {
            let Some(encoded) = encode(block) else {
                return Ok(());
            };
            let actual =
                decode(&encoded, block.len()).map_err(|error| format!("{name} decode: {error}"))?;
            if actual != block {
                return Err(format!(
                    "{name}: {} workload did not round-trip bitwise",
                    self.name
                ));
            }
            total_bytes += size(&encoded);
        }

        let repeats = self.options.repeats;
        let mut encode_ns = Vec::with_capacity(repeats);
        let mut decode_ns = Vec::with_capacity(repeats);
        let n = self.points.len() as f64;
        for _ in 0..repeats {
            let start = Instant::now();
            let encoded: Vec<_> = blocks()
                .map(|block| encode(black_box(block)).unwrap())
                .collect();
            encode_ns.push(start.elapsed().as_secs_f64() * 1e9 / n);

            let start = Instant::now();
            for (block, bytes) in blocks().zip(&encoded) {
                black_box(decode(black_box(bytes), block.len())?);
            }
            decode_ns.push(start.elapsed().as_secs_f64() * 1e9 / n);
        }
        encode_ns.sort_unstable_by(f64::total_cmp);
        decode_ns.sort_unstable_by(f64::total_cmp);
        println!(
            "{}\t{name}\t{}\t{block_size}\t{total_bytes}\t{:.2}\t{:.1}\t{:.1}",
            self.name,
            self.points.len(),
            total_bytes as f64 * 8.0 / n,
            encode_ns[repeats / 2],
            decode_ns[repeats / 2]
        );
        Ok(())
    }
}
