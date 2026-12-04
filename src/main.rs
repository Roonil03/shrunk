use std::env;
use std::fmt::Display;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use shrunk::gen::{generate, Pattern};
use shrunk::{Agg, Block, Codec, Db, Point, Predicate, Query, QueryStats, DEFAULT_BLOCK_POINTS};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// Write one line to stdout. Returns `Ok(false)` on a closed pipe so callers
/// can stop without aborting (release builds use `panic = "abort"`).
fn emit_line(line: impl std::fmt::Display) -> Result<bool, String> {
    match writeln!(io::stdout(), "{line}") {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print!("{}", help_text());
        return Ok(());
    }
    match args[0].as_str() {
        "seed" => cmd_seed(&args[1..]),
        "ingest" => cmd_ingest(&args[1..]),
        "delete" => cmd_delete(&args[1..]),
        "retain" => cmd_retain(&args[1..]),
        "rollup" => cmd_rollup(&args[1..]),
        "query" => cmd_query(&args[1..]),
        "stats" => cmd_stats(&args[1..]),
        "bench" => cmd_bench(&args[1..]),
        "codec-bench" => cmd_codec_bench(&args[1..]),
        "segment-bench" => cmd_segment_bench(&args[1..]),
        "demo" => cmd_demo(&args[1..]),
        other => Err(format!("unknown command {other:?}\n\n{}", help_text())),
    }
}

fn help_text() -> &'static str {
    "shrunk - a tiny time series database with queryable compression

usage:
  shrunk seed <db> --series NAME [--pattern cpu|counter|constant|noise|saw|oscillating]
                 [--points N] [--interval MS] [--start MS] [--block-size N]
  shrunk ingest <db> --series NAME --file PATH
  shrunk query <db> --series NAME [--from MS] [--to MS] [--agg count|sum|min|max|avg]
                [--gt X|--ge X|--lt X|--le X|--eq X|--ne X]
                [--every MS] [--limit N] [--csv] [--explain]
  shrunk delete <db> --series NAME [--from MS] [--to MS] [--drop-series]
  shrunk retain <db> --since MS
  shrunk retain <db> --now MS --window MS
  shrunk rollup <db> --series NAME --target NAME --every MS --agg count|sum|min|max|avg
                 [--from MS] [--to MS]
  shrunk stats <db>
  shrunk bench [--points N] [--pattern NAME] [--block-size N]
  shrunk codec-bench [--points N] [--block-size N]
  shrunk segment-bench [--points N] [--block-size N] [--min-seg N] [--max-seg N]
  shrunk demo [--points N]

notes:
  timestamps are milliseconds. time ranges are inclusive.
  --every with --agg returns epoch-aligned buckets; --csv is supported.
  retention is explicit event-time maintenance, applied to every series.
  values are f64. queries skip blocks using time and value bounds, and
  full-block aggregates use metadata instead of decompressing the block.
"
}

const GENERATED_BATCH_POINTS: usize = 1_000_000;
const MAX_GENERATED_POINTS: usize = 16_000_000;
const MAX_CSV_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CSV_POINTS: usize = 1_000_000;

fn write_generated(db: &mut Db, series: &str, points: &[Point]) -> Result<(), String> {
    for chunk in points.chunks(GENERATED_BATCH_POINTS) {
        db.write_many(series, chunk).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn points_arg(args: &[String], default: usize) -> Result<usize, String> {
    let points: usize = number(flag(args, "--points"), "--points", default)?;
    require_positive(points, "--points")?;
    if points > MAX_GENERATED_POINTS {
        return Err(format!("--points must be at most {MAX_GENERATED_POINTS}"));
    }
    Ok(points)
}

fn cmd_seed(args: &[String]) -> Result<(), String> {
    validate_options(
        args,
        1,
        &[
            "--series",
            "--pattern",
            "--points",
            "--interval",
            "--start",
            "--block-size",
        ],
        &[],
    )?;
    let path = db_arg(args)?;
    if path.exists() {
        return Err(format!(
            "{} already exists; choose another path or remove it",
            path.display()
        ));
    }
    let series = flag(args, "--series").unwrap_or("metric");
    let pattern_s = flag(args, "--pattern").unwrap_or("cpu");
    let pattern = Pattern::parse(pattern_s).ok_or_else(|| {
        format!("unknown pattern {pattern_s:?} (cpu, counter, constant, noise, saw, oscillating)")
    })?;
    let points = points_arg(args, 100_000)?;
    let interval: i64 = number(flag(args, "--interval"), "--interval", 1000)?;
    let start: i64 = number(flag(args, "--start"), "--start", 1_700_000_000_000)?;
    let block_size: usize = number(
        flag(args, "--block-size"),
        "--block-size",
        DEFAULT_BLOCK_POINTS,
    )?;
    require_positive(block_size, "--block-size")?;

    let batch = generate(pattern, points, start, interval);
    let mut db = Db::with_block_size(block_size);
    let t0 = Instant::now();
    write_generated(&mut db, series, &batch)?;
    let ingest = t0.elapsed();
    let t1 = Instant::now();
    db.save(&path).map_err(|e| e.to_string())?;
    let save = t1.elapsed();

    println!(
        "seeded {} points into {:?} ({}, block size {}) in {:.0} ms ({}), saved in {:.0} ms",
        points,
        series,
        pattern.name(),
        db.block_size(),
        ingest.as_secs_f64() * 1000.0,
        rate(points, ingest),
        save.as_secs_f64() * 1000.0
    );
    print_summaries(&db);
    Ok(())
}

fn cmd_ingest(args: &[String]) -> Result<(), String> {
    validate_options(args, 1, &["--series", "--file"], &[])?;
    let path = db_arg(args)?;
    let series = require_flag(args, "--series")?;
    let file = require_flag(args, "--file")?;
    let input = fs::File::open(file).map_err(|e| format!("open {file}: {e}"))?;
    let meta = input.metadata().map_err(|e| format!("stat {file}: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_CSV_BYTES {
        return Err(format!(
            "input must be a regular CSV file of at most {MAX_CSV_BYTES} bytes"
        ));
    }
    let mut text = String::new();
    input
        .take(MAX_CSV_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("read {file}: {e}"))?;
    if text.len() as u64 > MAX_CSV_BYTES {
        return Err(format!("CSV exceeds {MAX_CSV_BYTES} byte limit"));
    }
    let points = parse_ingest_csv(&text)?;

    let mut db = Db::load_or_new(&path).map_err(|e| e.to_string())?;
    let before = db.point_count();
    let t0 = Instant::now();
    // One atomic batch: a duplicate or out-of-order line cannot leave a
    // partially ingested file behind.
    db.write_many(series, &points).map_err(|e| e.to_string())?;
    db.save(&path).map_err(|e| e.to_string())?;
    let added = db.point_count() - before;
    println!(
        "ingested {} points into {:?} in {:.0} ms ({})",
        added,
        series,
        t0.elapsed().as_secs_f64() * 1000.0,
        rate(added as usize, t0.elapsed())
    );
    print_summaries(&db);
    Ok(())
}

fn cmd_query(args: &[String]) -> Result<(), String> {
    validate_options(
        args,
        1,
        &[
            "--series", "--from", "--to", "--agg", "--limit", "--gt", "--ge", "--lt", "--le",
            "--eq", "--ne", "--every",
        ],
        &["--csv", "--explain"],
    )?;
    let path = db_arg(args)?;
    let series = require_flag(args, "--series")?;
    let from: i64 = number(flag(args, "--from"), "--from", i64::MIN)?;
    let to: i64 = number(flag(args, "--to"), "--to", i64::MAX)?;
    let limit: Option<usize> = match flag(args, "--limit") {
        Some(v) => Some(v.parse().map_err(|_| format!("invalid --limit {v:?}"))?),
        None => None,
    };
    let explain = args.iter().any(|a| a == "--explain");
    let csv = args.iter().any(|a| a == "--csv");

    let db = Db::open(&path).map_err(|e| e.to_string())?;
    let pred = parse_predicate(args)?;

    if let Some(every) = flag(args, "--every") {
        if pred.is_some() || limit.is_some() {
            return Err("--every cannot be used with a value filter or --limit".into());
        }
        let interval: i64 = number(Some(every), "--every", 1)?;
        let agg = parse_agg(require_flag(args, "--agg")?)?;
        let result = db
            .downsample(series, from, to, interval, agg)
            .map_err(|e| e.to_string())?;
        return print_points(&result, csv, explain);
    }

    if let Some(agg_s) = flag(args, "--agg") {
        if limit.is_some() || csv {
            return Err("--limit and --csv cannot be used with --agg".into());
        }
        let agg = parse_agg(agg_s)?;
        let res = db
            .aggregate(series, from, to, agg, pred)
            .map_err(|e| e.to_string())?;
        let emitted = match res.value {
            Some(v) => emit_line(format_aggregate(v))?,
            None => emit_line("null")?,
        };
        if !emitted {
            return Ok(());
        }
        if explain {
            print_query_stats(&res.stats)?;
        }
        return Ok(());
    }

    let mut q = Query::new(series, from, to);
    if let Some(p) = pred {
        q = q.filter(p);
    }
    if let Some(n) = limit {
        q = q.limit(n);
    }
    let res = db.query(&q).map_err(|e| e.to_string())?;

    print_points(&res, csv, explain)
}

fn format_aggregate(value: f64) -> String {
    let fixed = format!("{value:.6}");
    match fixed.parse::<f64>() {
        Ok(rounded) if rounded.to_bits() == value.to_bits() => fixed,
        _ => value.to_string(),
    }
}

fn print_points(res: &shrunk::QueryResult, csv: bool, explain: bool) -> Result<(), String> {
    if csv && !emit_line("timestamp,value")? {
        return Ok(());
    }
    for p in &res.points {
        let line = if csv {
            format!("{},{}", p.ts, p.value)
        } else {
            format!("{} {}", p.ts, p.value)
        };
        if !emit_line(line)? {
            return Ok(());
        }
    }
    if explain {
        print_query_stats(&res.stats)?;
    }
    Ok(())
}

fn parse_agg(name: &str) -> Result<Agg, String> {
    Agg::parse(name)
        .ok_or_else(|| format!("unknown aggregate {name:?} (count, sum, min, max, avg)"))
}

fn cmd_delete(args: &[String]) -> Result<(), String> {
    validate_options(args, 1, &["--series", "--from", "--to"], &["--drop-series"])?;
    let path = db_arg(args)?;
    let series = require_flag(args, "--series")?;
    let drop_series = args.iter().any(|arg| arg == "--drop-series");
    if drop_series && (flag(args, "--from").is_some() || flag(args, "--to").is_some()) {
        return Err("--drop-series cannot be used with --from or --to".into());
    }
    let from = number(flag(args, "--from"), "--from", i64::MIN)?;
    let to = number(flag(args, "--to"), "--to", i64::MAX)?;
    let mut db = Db::open_rw(&path).map_err(|e| e.to_string())?;
    let deleted = if drop_series {
        db.delete_series(series).map_err(|e| e.to_string())?
    } else {
        db.delete_range(series, from, to)
            .map_err(|e| e.to_string())?
            .points_deleted
    };
    println!("deleted {deleted} points from {series:?}");
    Ok(())
}

fn retention_cutoff(args: &[String]) -> Result<i64, String> {
    match (flag(args, "--since"), flag(args, "--window")) {
        (Some(since), None) => {
            if flag(args, "--now").is_some() {
                return Err("--now requires --window".into());
            }
            number(Some(since), "--since", i64::MIN)
        }
        (None, Some(window)) => {
            let window: i64 = number(Some(window), "--window", 1)?;
            if window <= 0 {
                return Err("--window must be positive".into());
            }
            let now: i64 = number(Some(require_flag(args, "--now")?), "--now", 0)?;
            Ok(now.saturating_sub(window))
        }
        _ => Err("use either --since MS or --now MS --window MS".into()),
    }
}

fn cmd_retain(args: &[String]) -> Result<(), String> {
    validate_options(args, 1, &["--since", "--now", "--window"], &[])?;
    let path = db_arg(args)?;
    let cutoff = retention_cutoff(args)?;
    let mut db = Db::open_rw(&path).map_err(|e| e.to_string())?;
    let result = db.retain_since(cutoff).map_err(|e| e.to_string())?;
    println!(
        "deleted {} points; retained timestamps >= {cutoff}",
        result.points_deleted
    );
    Ok(())
}

fn cmd_rollup(args: &[String]) -> Result<(), String> {
    validate_options(
        args,
        1,
        &["--series", "--target", "--every", "--agg", "--from", "--to"],
        &[],
    )?;
    let path = db_arg(args)?;
    let source = require_flag(args, "--series")?;
    let target = require_flag(args, "--target")?;
    let interval: i64 = number(Some(require_flag(args, "--every")?), "--every", 1)?;
    let agg = parse_agg(require_flag(args, "--agg")?)?;
    let from = number(flag(args, "--from"), "--from", i64::MIN)?;
    let to = number(flag(args, "--to"), "--to", i64::MAX)?;
    let mut db = Db::open_rw(&path).map_err(|e| e.to_string())?;
    let count = db
        .rollup(source, target, from, to, interval, agg)
        .map_err(|e| e.to_string())?;
    println!("materialized {count} buckets from {source:?} into {target:?}");
    Ok(())
}

fn cmd_stats(args: &[String]) -> Result<(), String> {
    validate_options(args, 1, &[], &[])?;
    let path = db_arg(args)?;
    let db = Db::open(&path).map_err(|e| e.to_string())?;
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!("database: {} ({})", path.display(), human_bytes(size));
    print_summaries(&db);
    Ok(())
}

fn cmd_bench(args: &[String]) -> Result<(), String> {
    validate_options(args, 0, &["--points", "--pattern", "--block-size"], &[])?;
    let points = points_arg(args, 1_000_000)?;
    let pattern_s = flag(args, "--pattern").unwrap_or("cpu");
    let pattern =
        Pattern::parse(pattern_s).ok_or_else(|| format!("unknown pattern {pattern_s:?}"))?;
    let block_size: usize = number(
        flag(args, "--block-size"),
        "--block-size",
        DEFAULT_BLOCK_POINTS,
    )?;
    require_positive(block_size, "--block-size")?;
    let series = "bench";
    let start = 1_700_000_000_000i64;
    let interval = 1000i64;

    let path = temp_path("bench");
    let _ = fs::remove_file(&path);

    let batch = generate(pattern, points, start, interval);
    let mut db = Db::with_block_size(block_size);
    let t0 = Instant::now();
    write_generated(&mut db, series, &batch)?;
    let ingest = t0.elapsed();
    let t1 = Instant::now();
    db.save(&path).map_err(|e| e.to_string())?;
    let save = t1.elapsed();
    let file_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let last_ts = start + (points as i64 - 1) * interval;

    let t2 = Instant::now();
    let db = Db::open(&path).map_err(|e| e.to_string())?;
    let load = t2.elapsed();

    let t3 = Instant::now();
    let scan = db
        .query(&Query::new(series, start, last_ts))
        .map_err(|e| e.to_string())?;
    let scan_time = t3.elapsed();

    let t4 = Instant::now();
    let agg = db
        .aggregate(series, start, last_ts, Agg::Avg, None)
        .map_err(|e| e.to_string())?;
    let agg_time = t4.elapsed();

    // A 1% time window with a high-value predicate: most blocks should be
    // rejected before decoding.
    let window = (points as i64 / 100).max(1) * interval;
    let t5 = Instant::now();
    let filtered = db
        .query(&Query::new(series, start, start + window).filter(Predicate::Gt(90.0)))
        .map_err(|e| e.to_string())?;
    let filter_time = t5.elapsed();

    println!(
        "shrunk bench: {points} points, pattern {}, block size {block_size}",
        pattern.name()
    );
    println!(
        "ingest     {:>8.1} ms  ({} )",
        ingest.as_secs_f64() * 1000.0,
        rate(points, ingest)
    );
    println!(
        "save       {:>8.1} ms  ({} on disk)",
        save.as_secs_f64() * 1000.0,
        human_bytes(file_size)
    );
    println!("open       {:>8.1} ms", load.as_secs_f64() * 1000.0);
    println!(
        "scan all   {:>8.1} ms  ({} points returned)",
        scan_time.as_secs_f64() * 1000.0,
        scan.points.len()
    );
    println!(
        "avg all    {:>8.1} ms  (value {:?}, {} blocks answered from metadata)",
        agg_time.as_secs_f64() * 1000.0,
        agg.value,
        agg.stats.fast_blocks
    );
    println!(
        "filtered   {:>8.1} ms  ({} points, {} blocks skipped of {})",
        filter_time.as_secs_f64() * 1000.0,
        filtered.points.len(),
        filtered.stats.compression_skips(),
        filtered.stats.blocks_total
    );
    print_summaries(&db);
    let _ = fs::remove_file(&path);
    Ok(())
}

fn cmd_codec_bench(args: &[String]) -> Result<(), String> {
    validate_options(args, 0, &["--points", "--block-size"], &[])?;
    let points = points_arg(args, 1_000_000)?;
    let block_size: usize = number(
        flag(args, "--block-size"),
        "--block-size",
        DEFAULT_BLOCK_POINTS,
    )?;
    require_positive(block_size, "--block-size")?;
    let start = 1_700_000_000_000i64;
    let interval = 1000i64;
    let patterns = [
        Pattern::Cpu,
        Pattern::Counter,
        Pattern::Constant,
        Pattern::Noise,
        Pattern::Saw,
        Pattern::Oscillating,
    ];

    println!(
        "codec-bench: {points} points per pattern, block size {block_size}; payload bytes only"
    );
    println!(
        "{:<10} {:<14} {:>9} {:>8} {:>11} {:>11}",
        "pattern", "codec", "b/pt", "ratio", "encode ns/pt", "decode ns/pt"
    );

    for pattern in patterns {
        let batch = generate(pattern, points, start, interval);
        let n = batch.len();
        // (name, bits/point, encode ns/point, decode ns/point)
        let mut rows: Vec<(&'static str, f64, f64, f64)> = Vec::new();
        for codec in Codec::ALL {
            let t0 = Instant::now();
            let mut encoded: Vec<Vec<u8>> = Vec::new();
            let mut applicable = true;
            for chunk in batch.chunks(block_size) {
                match codec.encode(chunk) {
                    Some(bytes) => encoded.push(bytes),
                    None => {
                        applicable = false;
                        break;
                    }
                }
            }
            let encode = t0.elapsed();
            if !applicable {
                continue;
            }
            let total: usize = encoded.iter().map(|b| b.len()).sum();

            let t1 = Instant::now();
            let mut decoded = 0usize;
            for (chunk, bytes) in batch.chunks(block_size).zip(&encoded) {
                match codec.decode(bytes, chunk.len()) {
                    Ok(points) => decoded += points.len(),
                    Err(e) => return Err(format!("{} decode failed: {e}", codec.name())),
                }
            }
            let decode = t1.elapsed();
            std::hint::black_box(decoded);

            let bits = (total * 8) as f64 / n as f64;
            rows.push((
                codec.name(),
                bits,
                encode.as_secs_f64() * 1e9 / n as f64,
                decode.as_secs_f64() * 1e9 / n as f64,
            ));
        }
        let best_bits = rows.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
        for (name, bits, encode_ns, decode_ns) in rows {
            let marker = if (bits - best_bits).abs() < 1e-9 {
                " *"
            } else {
                ""
            };
            println!(
                "{:<10} {:<14} {:>9.2} {:>7.1}x {:>11.1} {:>11.1}{}",
                pattern.name(),
                name,
                bits,
                128.0 / bits,
                encode_ns,
                decode_ns,
                marker
            );
        }
    }
    Ok(())
}

/// Leading-zero counts of adjacent XORs, used as the local-fluctuation signal
/// for the WZS-style segmentation prototype.
fn leading_zeros(points: &[Point]) -> Vec<f64> {
    let mut out = Vec::with_capacity(points.len());
    out.push(64.0);
    let mut prev = points[0].value.to_bits();
    for p in &points[1..] {
        let bits = p.value.to_bits();
        let xor = prev ^ bits;
        out.push(if xor == 0 {
            64.0
        } else {
            xor.leading_zeros() as f64
        });
        prev = bits;
    }
    out
}

/// Greedy variance segmentation: grow a segment until adding the next point
/// would push the leading-zero variance above `threshold`, bounded by
/// `min_len`/`max_len`.
fn variance_segments(
    lz: &[f64],
    min_len: usize,
    max_len: usize,
    threshold: f64,
) -> Vec<(usize, usize)> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    while start < lz.len() {
        let mut end = (start + min_len).min(lz.len());
        let mut sum = 0.0;
        let mut sumsq = 0.0;
        for v in &lz[start..end] {
            sum += *v;
            sumsq += *v * *v;
        }
        while end < lz.len() && end - start < max_len {
            let v = lz[end];
            let next_sum = sum + v;
            let next_sumsq = sumsq + v * v;
            let len = (end - start + 1) as f64;
            let mean = next_sum / len;
            let variance = (next_sumsq / len - mean * mean).max(0.0);
            if variance > threshold {
                break;
            }
            sum = next_sum;
            sumsq = next_sumsq;
            end += 1;
        }
        segments.push((start, end));
        start = end;
    }
    segments
}

fn cmd_segment_bench(args: &[String]) -> Result<(), String> {
    validate_options(
        args,
        0,
        &[
            "--points",
            "--block-size",
            "--min-seg",
            "--max-seg",
            "--lz-variance",
        ],
        &[],
    )?;
    let points = points_arg(args, 1_000_000)?;
    let block_size: usize = number(
        flag(args, "--block-size"),
        "--block-size",
        DEFAULT_BLOCK_POINTS,
    )?;
    require_positive(block_size, "--block-size")?;
    let min_seg: usize = number(flag(args, "--min-seg"), "--min-seg", 128)?;
    let max_seg: usize = number(flag(args, "--max-seg"), "--max-seg", 4096)?;
    let threshold: f64 = number(flag(args, "--lz-variance"), "--lz-variance", 16.0)?;
    let start = 1_700_000_000_000i64;
    let interval = 1000i64;
    let patterns = [
        Pattern::Cpu,
        Pattern::Counter,
        Pattern::Constant,
        Pattern::Noise,
        Pattern::Saw,
        Pattern::Oscillating,
    ];

    println!(
        "segment-bench: {points} points per pattern, fixed block {block_size}, \
         variance segments {min_seg}..={max_seg} (threshold {threshold}); includes block headers"
    );
    println!(
        "{:<12} {:>10} {:>11} {:>10} {:>9} {:>9} {:>10}",
        "pattern", "fixed b/pt", "fixed@avg", "seg b/pt", "change", "segments", "avg len"
    );

    for pattern in patterns {
        let batch = generate(pattern, points, start, interval);

        let fixed: usize = batch
            .chunks(block_size)
            .map(|chunk| Block::build(chunk).stored_bytes())
            .sum();

        let lz = leading_zeros(&batch);
        let segments =
            variance_segments(&lz, min_seg.max(1), max_seg.max(min_seg.max(1)), threshold);
        let segmented: usize = segments
            .iter()
            .map(|&(a, b)| Block::build(&batch[a..b]).stored_bytes())
            .sum();

        // Fair baseline: fixed blocks with the same average length as the
        // variance segments, so the comparison isolates segmentation from the
        // block-header savings of simply using larger blocks.
        let avg_len = (batch.len() / segments.len().max(1)).max(1);
        let fixed_avg: usize = batch
            .chunks(avg_len)
            .map(|chunk| Block::build(chunk).stored_bytes())
            .sum();

        let bits = |n: usize| (n * 8) as f64 / batch.len() as f64;
        let change = (segmented as f64 / fixed_avg as f64 - 1.0) * 100.0;
        println!(
            "{:<12} {:>10.2} {:>11.2} {:>10.2} {:>8.2}% {:>9} {:>10.1}",
            pattern.name(),
            bits(fixed),
            bits(fixed_avg),
            bits(segmented),
            change,
            segments.len(),
            avg_len as f64
        );
    }
    Ok(())
}

fn cmd_demo(args: &[String]) -> Result<(), String> {
    validate_options(args, 0, &["--points"], &[])?;
    let points = points_arg(args, 200_000)?;
    let path = temp_path("demo");
    let _ = fs::remove_file(&path);

    let start = 1_700_000_000_000i64;
    let interval = 1000i64;
    let specs = [
        ("cpu.load", Pattern::Cpu),
        ("requests.total", Pattern::Counter),
        ("thermostat.setpoint", Pattern::Constant),
    ];

    let mut db = Db::with_block_size(DEFAULT_BLOCK_POINTS);
    let t0 = Instant::now();
    for (name, pattern) in specs {
        let batch = generate(pattern, points, start, interval);
        write_generated(&mut db, name, &batch)?;
    }
    let ingest = t0.elapsed();
    db.save(&path).map_err(|e| e.to_string())?;
    let file_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let db = Db::open(&path).map_err(|e| e.to_string())?;

    println!(
        "seeded {} series x {} points with {:?} in {:.0} ms; file {}",
        specs.len(),
        points,
        specs[1].1,
        ingest.as_secs_f64() * 1000.0,
        human_bytes(file_size)
    );
    print_summaries(&db);

    let last_ts = start + (points as i64 - 1) * interval;
    let avg = db
        .aggregate("cpu.load", start, last_ts, Agg::Avg, None)
        .map_err(|e| e.to_string())?;
    println!(
        "\navg(cpu.load) over all points = {:.4} ({} of {} blocks read from metadata)",
        avg.value.unwrap_or(f64::NAN),
        avg.stats.fast_blocks,
        avg.stats.blocks_total
    );

    let window_start = start + (points as i64 * 9 / 10) * interval;
    let window_end = window_start + 299_000;
    let res = db
        .query(&Query::new("cpu.load", window_start, window_end))
        .map_err(|e| e.to_string())?;
    println!(
        "query cpu.load over 300 s: {} points returned",
        res.points.len()
    );
    print_query_stats(&res.stats)?;

    let spikes = db
        .query(
            &Query::new("cpu.load", start, last_ts)
                .filter(Predicate::Gt(90.0))
                .limit(10),
        )
        .map_err(|e| e.to_string())?;
    println!(
        "query whole series with value > 90 (limit 10): {} spike points returned",
        spikes.points.len()
    );
    print_query_stats(&spikes.stats)?;

    let cnt = db
        .aggregate("cpu.load", window_start, window_end, Agg::Count, None)
        .map_err(|e| e.to_string())?;
    println!(
        "count over the same 300 s = {:?} ({} of {} blocks answered from metadata)",
        cnt.value, cnt.stats.fast_blocks, cnt.stats.blocks_total
    );

    let _ = fs::remove_file(&path);
    Ok(())
}

fn escape_series_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            // Escape backslashes so literal escape text remains distinguishable.
            ch if ch == '\\' || ch.is_control() => escaped.extend(ch.escape_debug()),
            // Unicode line separators and bidirectional formatting can also
            // alter the appearance of surrounding table text.
            '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => escaped.extend(ch.escape_unicode()),
            ch => escaped.push(ch),
        }
    }
    escaped
}

fn print_summaries(db: &Db) {
    println!(
        "\n{:<20} {:>10} {:>8} {:>11} {:>11} {:>8} {:>8}  codecs",
        "series", "points", "blocks", "stored", "raw", "ratio", "bits/pt"
    );
    let mut total_points = 0u64;
    let mut total_stored = 0usize;
    let mut total_raw = 0u64;
    for s in db.summaries() {
        total_points += s.points;
        total_stored += s.stored_bytes;
        total_raw += s.raw_bytes;
        let codecs = s
            .codecs
            .iter()
            .map(|c| format!("{} {}b/{}B", c.codec, c.blocks, c.bytes))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "{:<20} {:>10} {:>8} {:>11} {:>11} {:>7.1}x {:>8.2}  {}",
            escape_series_name(&s.name),
            s.points,
            s.blocks,
            human_bytes(s.stored_bytes as u64),
            human_bytes(s.raw_bytes),
            s.ratio(),
            s.bits_per_point(),
            codecs
        );
    }
    let ratio = if total_stored == 0 {
        0.0
    } else {
        total_raw as f64 / total_stored as f64
    };
    println!(
        "{:<20} {:>10} {:>8} {:>11} {:>11} {:>7.1}x",
        "total",
        total_points,
        "",
        human_bytes(total_stored as u64),
        human_bytes(total_raw),
        ratio
    );
    println!();
}

fn print_query_stats(stats: &QueryStats) -> Result<(), String> {
    write_query_stats(&mut io::stderr(), stats).or_else(|e| {
        if e.kind() == io::ErrorKind::BrokenPipe {
            Ok(())
        } else {
            Err(e.to_string())
        }
    })
}

fn write_query_stats(out: &mut impl Write, stats: &QueryStats) -> io::Result<()> {
    let limit_note = if stats.blocks_skipped_limit > 0 {
        format!(", {} left unread after limit", stats.blocks_skipped_limit)
    } else {
        String::new()
    };
    writeln!(
        out,
        "blocks: {} total, {} visited, {} decoded, {} skipped ({} time, {} value){}{}",
        stats.blocks_total,
        stats.blocks_visited,
        stats.blocks_decoded,
        stats.compression_skips(),
        stats.blocks_skipped_time,
        stats.blocks_skipped_value,
        if stats.fast_blocks > 0 {
            format!(", {} answered from metadata", stats.fast_blocks)
        } else {
            String::new()
        },
        limit_note
    )?;
    writeln!(
        out,
        "read: {} points from {} bytes of compressed payload{}",
        stats.points_decoded,
        stats.bytes_decoded,
        if stats.pending_points > 0 {
            format!("; {} pending points in series", stats.pending_points)
        } else {
            String::new()
        }
    )
}

fn parse_predicate(args: &[String]) -> Result<Option<Predicate>, String> {
    type Ctor = fn(f64) -> Predicate;
    let checks: [(&str, Ctor); 6] = [
        ("--gt", Predicate::Gt),
        ("--ge", Predicate::Ge),
        ("--lt", Predicate::Lt),
        ("--le", Predicate::Le),
        ("--eq", Predicate::Eq),
        ("--ne", Predicate::Ne),
    ];
    let mut found = None;
    for (name, make) in checks {
        if let Some(v) = flag(args, name) {
            if found.is_some() {
                return Err("use only one of --gt/--ge/--lt/--le/--eq/--ne".into());
            }
            let x: f64 = v
                .parse()
                .map_err(|_| format!("invalid {name} value {v:?}"))?;
            found = Some(make(x));
        }
    }
    Ok(found)
}

fn db_arg(args: &[String]) -> Result<PathBuf, String> {
    args.first()
        .filter(|s| !s.starts_with("--"))
        .map(PathBuf::from)
        .ok_or_else(|| "missing database path".to_string())
}

/// Parse the intentionally small numeric CSV format used by `ingest`.
/// Blank lines and comment lines are ignored; a single conventional header is
/// accepted only as the first non-comment record. Every data row must contain
/// exactly two comma-separated fields.
fn parse_ingest_csv(text: &str) -> Result<Vec<Point>, String> {
    let mut points = Vec::new();
    let mut first_record = true;
    for (index, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if first_record {
            first_record = false;
            if line == "timestamp,value" {
                continue;
            }
        }
        let mut fields = line.split(',');
        let (ts_text, value_text) = match (fields.next(), fields.next(), fields.next()) {
            (Some(ts), Some(value), None) => (ts.trim(), value.trim()),
            _ => {
                return Err(format!(
                    "line {}: expected exactly two CSV fields: integer_ms,value (got {:?})",
                    index + 1,
                    line
                ))
            }
        };
        let ts = ts_text.parse::<i64>().map_err(|_| {
            format!(
                "line {}: invalid integer timestamp {:?}",
                index + 1,
                ts_text
            )
        })?;
        let value = value_text
            .parse::<f64>()
            .map_err(|_| format!("line {}: invalid numeric value {:?}", index + 1, value_text))?;
        if points.len() >= MAX_CSV_POINTS {
            return Err(format!(
                "line {}: CSV exceeds {MAX_CSV_POINTS} point limit",
                index + 1
            ));
        }
        if points.len() == points.capacity() {
            points
                .try_reserve(1024)
                .map_err(|_| format!("line {}: CSV allocation failed", index + 1))?;
        }
        points.push(Point { ts, value });
    }
    Ok(points)
}

/// Ensure command arguments contain only declared positional arguments and
/// options, and reject repeated, missing, or valueless option arguments.
fn validate_options(
    args: &[String],
    positional_count: usize,
    valued: &[&str],
    switches: &[&str],
) -> Result<(), String> {
    if args.len() < positional_count {
        return Err("missing database path".into());
    }
    for (index, arg) in args.iter().take(positional_count).enumerate() {
        if arg.starts_with('-') {
            return Err(format!(
                "unexpected option {arg:?} where positional argument {} is required",
                index + 1
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut index = positional_count;
    while index < args.len() {
        let option = &args[index];
        if !option.starts_with('-') {
            return Err(format!("unexpected positional argument {option:?}"));
        }
        if !seen.insert(option.as_str()) {
            return Err(format!("option {option} specified more than once"));
        }
        if valued.contains(&option.as_str()) {
            let value = args
                .get(index + 1)
                .ok_or_else(|| format!("missing value for {option}"))?;
            if value.starts_with("--") {
                return Err(format!("missing value for {option}"));
            }
            index += 2;
        } else if switches.contains(&option.as_str()) {
            index += 1;
        } else {
            return Err(format!("unknown option {option}"));
        }
    }
    Ok(())
}

fn require_positive(value: usize, name: &str) -> Result<(), String> {
    if value == 0 {
        Err(format!("{name} must be greater than zero"))
    } else {
        Ok(())
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(|s| s.as_str())
}

fn require_flag<'a>(args: &'a [String], name: &str) -> Result<&'a str, String> {
    flag(args, name).ok_or_else(|| format!("missing {name}"))
}

fn number<T>(value: Option<&str>, name: &str, default: T) -> Result<T, String>
where
    T: FromStr,
    T::Err: Display,
{
    match value {
        None => Ok(default),
        Some(s) => s.parse().map_err(|e| format!("invalid {name} {s:?}: {e}")),
    }
}

fn rate(points: usize, elapsed: std::time::Duration) -> String {
    let secs = elapsed.as_secs_f64().max(1e-9);
    let per_sec = points as f64 / secs;
    if per_sec >= 1_000_000.0 {
        format!("{:.2}M points/s", per_sec / 1_000_000.0)
    } else {
        format!("{:.0}k points/s", per_sec / 1000.0)
    }
}

fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn temp_path(tag: &str) -> PathBuf {
    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut p = env::temp_dir();
    p.push(format!(
        "shrunk-{tag}-{}-{nanos}-{}.db",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    p
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn ingest_limits_match_the_written_spec() {
        assert_eq!(MAX_CSV_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_CSV_POINTS, 1_000_000);
        assert_eq!(GENERATED_BATCH_POINTS, 1_000_000);
        assert_eq!(MAX_GENERATED_POINTS, 16_000_000);
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn summary_name_escapes_all_terminal_control_characters() {
        let controls: String = (0..=0x1f)
            .chain(0x7f..=0x9f)
            .map(|code| char::from_u32(code).unwrap())
            .collect();
        let escaped = escape_series_name(&controls);
        assert!(escaped.chars().all(|ch| ch.is_ascii_graphic()));
        assert_eq!(escaped.matches('\\').count(), controls.chars().count());
        assert_eq!(
            escape_series_name("left\u{2028}\u{2029}\u{2066}right\u{2069}"),
            r"left\u{2028}\u{2029}\u{2066}right\u{2069}"
        );
    }

    #[test]
    fn ingest_csv_accepts_header_and_reports_physical_line_numbers() {
        let points = parse_ingest_csv("# generated\ntimestamp,value\n10,1.25\n11,-2\n").unwrap();
        assert_eq!(points, vec![Point::new(10, 1.25), Point::new(11, -2.0)]);

        let err = parse_ingest_csv("timestamp,value\n10,1\n11,2,extra\n").unwrap_err();
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn ingest_csv_rejects_missing_fields_and_non_header_text() {
        let err = parse_ingest_csv("timestamp,value\n12\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        let err = parse_ingest_csv("oops\n12,3\n").unwrap_err();
        assert!(err.contains("line 1"), "{err}");
        assert!(parse_ingest_csv("1,2\t3\n").is_err());
    }

    #[test]
    fn cli_rejects_unknown_duplicate_and_missing_options() {
        assert!(
            validate_options(&strings(&["db", "--wat"]), 1, &["--series"], &[])
                .unwrap_err()
                .contains("unknown option")
        );
        assert!(
            validate_options(&strings(&["db", "--series"]), 1, &["--series"], &[])
                .unwrap_err()
                .contains("missing value")
        );
        assert!(validate_options(
            &strings(&["db", "--series", "x", "--series", "y"]),
            1,
            &["--series"],
            &[]
        )
        .unwrap_err()
        .contains("more than once"));
    }

    #[test]
    fn benchmark_rejects_empty_workloads() {
        assert!(require_positive(0, "--points")
            .unwrap_err()
            .contains("greater than zero"));
        assert!(require_positive(4, "--points").is_ok());
    }

    #[test]
    fn generated_points_are_capped() {
        let too_many = (MAX_GENERATED_POINTS + 1).to_string();
        let args = strings(&["--points", too_many.as_str()]);
        assert!(points_arg(&args, 1_000).unwrap_err().contains("at most"));
        assert!(points_arg(&strings(&["--points", "0"]), 1_000).is_err());
        assert_eq!(
            points_arg(&strings(&["--points", "1000"]), 10).unwrap(),
            1000
        );
    }
}
