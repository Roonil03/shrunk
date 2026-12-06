#[path = "support/workloads.rs"]
mod workloads;

use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shrunk::{Db, Point, Query, DEFAULT_BLOCK_POINTS};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SERIES: &str = "samples";
const DEFAULT_POINTS: usize = 1_000_000;
const DEFAULT_REPEATS: usize = 5;
const BATCH_POINTS: usize = 64 * DEFAULT_BLOCK_POINTS;
const SCRATCH_PARENT_ENV: &str = "SHRUNK_WORKLOAD_SCRATCH_DIR";
const USAGE: &str =
    "usage: workload_lab <workload> [points] [repeats]\n       workload_lab --csv <path> [repeats]\n\
     CSV on non-Unix platforms requires SHRUNK_WORKLOAD_SCRATCH_DIR to name a private directory.";

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let choice = args.next().ok_or(USAGE)?;
    if choice == "--help" || choice == "-h" {
        println!("{USAGE}\nworkloads: {}", workloads::NAMES.join(", "));
        return Ok(());
    }

    let is_csv = choice == "--csv";
    let (name, points) = if is_csv {
        let path = args.next().ok_or("--csv needs a path")?;
        ("csv", read_points(BufReader::new(File::open(path)?))?)
    } else {
        let name = workloads::NAMES
            .into_iter()
            .find(|name| choice == *name)
            .ok_or_else(|| format!("unknown workload {choice:?}\n{USAGE}"))?;
        let count = positive_arg(args.next(), DEFAULT_POINTS, "points")?;
        (name, workloads::generate(name, count))
    };
    let repeats = positive_arg(args.next(), DEFAULT_REPEATS, "repeats")?;
    if args.next().is_some() {
        return Err(USAGE.into());
    }

    let parent = scratch_parent(env::var_os(SCRATCH_PARENT_ENV), is_csv && cfg!(not(unix)))?;
    let dir = ScratchDir::create(&parent)?;
    let snapshot = dir.path.join("workload.shrunk");
    let trials = (0..repeats)
        .map(|_| measure(&points, &snapshot))
        .collect::<Result<Vec<_>>>();
    let trials = match (trials, dir.remove()) {
        (Ok(trials), Ok(())) => trials,
        (Err(err), Err(cleanup)) => return Err(format!("{err}\n{cleanup}").into()),
        (Err(err), _) | (_, Err(err)) => return Err(err),
    };
    print_metrics(name, points.len(), &trials);
    Ok(())
}

fn positive_arg(arg: Option<OsString>, default: usize, label: &str) -> Result<usize> {
    let Some(arg) = arg else {
        return Ok(default);
    };
    arg.to_str()
        .and_then(|text| text.parse().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("{label} must be a positive integer, got {arg:?}").into())
}

fn scratch_parent(selected: Option<OsString>, required: bool) -> Result<PathBuf> {
    match selected {
        Some(path) => Ok(PathBuf::from(path)),
        None if required => Err(format!(
            "set {SCRATCH_PARENT_ENV} to an existing private directory before running a CSV workload"
        )
        .into()),
        None => Ok(env::temp_dir()),
    }
}

fn read_points(reader: impl BufRead) -> Result<Vec<Point>> {
    let mut points = Vec::new();
    let mut first_record = true;
    for (index, line) in reader.lines().enumerate() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let allow_header = std::mem::take(&mut first_record);
        if allow_header && line == "timestamp,value" {
            continue;
        }
        let row = index + 1;
        let (ts, value) = line
            .split_once(',')
            .ok_or_else(|| format!("line {row}: expected timestamp,value"))?;
        let ts = ts
            .trim()
            .parse::<i64>()
            .map_err(|err| format!("line {row}: invalid timestamp: {err}"))?;
        let value = value
            .trim()
            .parse::<f64>()
            .map_err(|err| format!("line {row}: invalid value: {err}"))?;
        points.push(Point::new(ts, value));
    }
    Ok(points)
}

struct ScratchDir {
    path: PathBuf,
    removed: bool,
}

impl ScratchDir {
    fn create(parent: &Path) -> Result<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let pid = std::process::id();
        let parent = parent.canonicalize()?;
        let path = parent.join(format!("shrunk-workload-{pid}-{nanos}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;

            validate_temp_parent(&parent, effective_uid()?)?;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&path)?;
        Ok(Self {
            path,
            removed: false,
        })
    }

    fn remove(mut self) -> Result<()> {
        fs::remove_dir_all(&self.path).map_err(|err| {
            format!(
                "failed to remove workload files at {}: {err}",
                self.path.display()
            )
        })?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if !self.removed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(unix)]
fn effective_uid() -> Result<u32> {
    let output = std::process::Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(|err| {
            format!("could not run /usr/bin/id -u to validate the temporary directory: {err}")
        })?;
    if !output.status.success() {
        return Err("/usr/bin/id -u failed to report the effective user ID".into());
    }
    Ok(std::str::from_utf8(&output.stdout)?.trim().parse()?)
}

#[cfg(unix)]
fn validate_temp_parent(parent: &Path, uid: u32) -> Result<()> {
    use std::os::unix::fs::MetadataExt;

    let root = Path::new("/");
    let system_temp = Path::new("/tmp");
    let root_owner = root.symlink_metadata()?.uid();
    // Check from the root down so each checked ancestor protects the next entry.
    let ancestors: Vec<_> = parent.ancestors().collect();
    for path in ancestors.into_iter().rev() {
        let metadata = path.symlink_metadata()?;
        // The reported root owner can differ from UID 0 in a remapped namespace.
        let system_owned = (path == root || path == system_temp) && metadata.uid() == root_owner;
        let trusted_owner = metadata.uid() == 0 || metadata.uid() == uid || system_owned;
        let shared_write = metadata.mode() & 0o022 != 0;
        let sticky = metadata.mode() & 0o1000 != 0;
        if !metadata.is_dir() || !trusted_owner || (shared_write && !sticky) {
            return Err(format!("unsafe temporary directory ancestor: {}", path.display()).into());
        }
    }
    Ok(())
}

struct Trial {
    encode: Duration,
    save: Duration,
    open: Duration,
    decode: Duration,
    range: Duration,
    bytes: u64,
    payload_bytes: usize,
    block_record_bytes: usize,
    blocks: usize,
    range_points: usize,
    range_blocks: usize,
}

fn measure(points: &[Point], snapshot: &Path) -> Result<Trial> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Err("workload must contain at least one point".into());
    };
    let len = (points.len() / 100).max(1);
    let start = (points.len() - len) / 2;
    let window = &points[start..start + len];

    let mut db = Db::new();
    let time = Instant::now();
    for batch in points.chunks(BATCH_POINTS) {
        db.write_many(SERIES, batch)?;
    }
    db.flush(SERIES)?;
    let encode = time.elapsed();
    let summary = db.summaries().pop().ok_or("missing series summary")?;

    let time = Instant::now();
    db.save(snapshot)?;
    let save = time.elapsed();
    drop(db);
    let bytes = fs::metadata(snapshot)?.len();

    let time = Instant::now();
    let db = Db::open(snapshot)?;
    let open = time.elapsed();

    let time = Instant::now();
    let scan = db.query(&Query::new(SERIES, first.ts, last.ts))?;
    let decode = time.elapsed();
    if scan.points != points {
        return Err("full scan differs from input".into());
    }
    drop(scan);

    let time = Instant::now();
    let result = db.query(&Query::new(SERIES, window[0].ts, window[len - 1].ts))?;
    let range = time.elapsed();
    if result.points != window {
        return Err("range query differs from input window".into());
    }

    Ok(Trial {
        encode,
        save,
        open,
        decode,
        range,
        bytes,
        payload_bytes: summary.payload_bytes,
        block_record_bytes: summary.stored_bytes,
        blocks: summary.blocks,
        range_points: result.points.len(),
        range_blocks: result.stats.blocks_decoded,
    })
}

fn median(trials: &[Trial], duration: impl Fn(&Trial) -> Duration) -> f64 {
    let mut durations: Vec<_> = trials.iter().map(duration).collect();
    durations.sort_unstable();
    let lo = durations[(durations.len() - 1) / 2].as_secs_f64();
    let hi = durations[durations.len() / 2].as_secs_f64();
    (lo + hi) / 2.0
}

fn print_metrics(workload: &str, points: usize, trials: &[Trial]) {
    let trial = &trials[0];
    let snapshot_bytes = trial.bytes;
    let payload_bytes = trial.payload_bytes;
    let block_overhead_bytes = trial.block_record_bytes - payload_bytes;
    let file_overhead_bytes = snapshot_bytes - trial.block_record_bytes as u64;
    let bytes_per_point = snapshot_bytes as f64 / points as f64;
    let encode_ns = median(trials, |trial| trial.encode) * 1e9 / points as f64;
    let decode_ns = median(trials, |trial| trial.decode) * 1e9 / points as f64;
    let save_ms = median(trials, |trial| trial.save) * 1e3;
    let open_ms = median(trials, |trial| trial.open) * 1e3;
    let range_us = median(trials, |trial| trial.range) * 1e6;
    let peak_rss_kib = peak_rss_kib().unwrap_or_else(|| "NA".to_string());
    println!(concat!(
        "workload,points,repeats,block_points,blocks,snapshot_bytes,payload_bytes,",
        "block_overhead_bytes,file_overhead_bytes,snapshot_bytes_per_point,",
        "encode_ns_per_point,decode_ns_per_point,save_ms,open_ms,range_us,range_points,range_blocks,peak_rss_kib"
    ));
    println!(
        "{workload},{points},{},{DEFAULT_BLOCK_POINTS},{},{snapshot_bytes},{payload_bytes},\
         {block_overhead_bytes},{file_overhead_bytes},{bytes_per_point:.4},\
         {encode_ns:.2},{decode_ns:.2},{save_ms:.3},{open_ms:.3},{range_us:.2},{},{},{peak_rss_kib}",
        trials.len(),
        trial.blocks,
        trial.range_points,
        trial.range_blocks,
    );
}

fn peak_rss_kib() -> Option<String> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shrunk::BLOCK_RECORD_OVERHEAD;

    #[test]
    fn scratch_parent_requires_explicit_selection_when_requested() -> Result<()> {
        let path = PathBuf::from("private-traces");
        assert!(scratch_parent(None, true).is_err());
        assert_eq!(
            scratch_parent(Some(path.clone().into_os_string()), true)?,
            path
        );
        assert_eq!(scratch_parent(None, false)?, env::temp_dir());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn scratch_directory_is_private_and_removed() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = ScratchDir::create(&env::temp_dir())?;
        let path = dir.path.clone();
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
        dir.remove()?;
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn scratch_cleanup_error_reports_the_path() -> Result<()> {
        let dir = ScratchDir::create(&env::temp_dir())?;
        let path = dir.path.clone();
        fs::remove_dir(&path)?;
        let error = dir.remove().unwrap_err().to_string();
        assert!(error.contains(&path.display().to_string()));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn scratch_rejects_a_shared_writable_non_sticky_ancestor() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = ScratchDir::create(&env::temp_dir())?;
        let shared = dir.path.join("shared");
        let child = shared.join("child");
        fs::create_dir_all(&child)?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o700))?;
        let uid = effective_uid()?;
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777))?;
        assert!(validate_temp_parent(&child, uid).is_err());
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777))?;
        validate_temp_parent(&child, uid)?;
        Ok(())
    }

    #[test]
    fn deterministic_workloads_roundtrip_partial_blocks() -> Result<()> {
        let dir = ScratchDir::create(&env::temp_dir())?;
        let snapshot = dir.path.join("test.shrunk");
        let count = DEFAULT_BLOCK_POINTS + 57;
        for name in workloads::NAMES {
            let points = workloads::generate(name, count);
            assert_eq!(points, workloads::generate(name, count));
            let trial = measure(&points, &snapshot)?;
            assert_eq!(trial.blocks, 2);
            assert_eq!(trial.range_points, count / 100);
            assert_eq!(trial.range_blocks, 1);
            assert_eq!(
                trial.block_record_bytes - trial.payload_bytes,
                2 * BLOCK_RECORD_OVERHEAD
            );
            assert!(trial.bytes > trial.block_record_bytes as u64);
        }
        Ok(())
    }

    #[test]
    fn csv_keeps_timestamps_and_value_bits() -> Result<()> {
        let csv = "# samples\ntimestamp,value\n-5, -0.0\n21, 23.15\n";
        assert_eq!(
            read_points(csv.as_bytes())?,
            [Point::new(-5, -0.0), Point::new(21, 23.15)]
        );
        assert!(read_points("timestamp,value\n1,2,3\n".as_bytes()).is_err());
        Ok(())
    }
}
