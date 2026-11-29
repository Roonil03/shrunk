use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Files(PathBuf);

impl Files {
    fn new() -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "shrunk-lifecycle-cli-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("test.db")
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stats_escapes_snapshot_series_names_without_changing_identity() {
    use shrunk::{Db, Point, Query};
    use std::process::Command;

    let files = Files::new();
    let path = files.db();
    let unicode_name = "cafe\u{301}-温度-👩\u{200d}🔬";
    let cases = [
        ("cpu.load", "cpu.load"),
        (unicode_name, unicode_name),
        ("metric\n", r"metric\n"),
        (r"metric\n", r"metric\\n"),
        (
            "controls\0\u{1b}\r\t\u{7f}\u{85}\u{9b}\u{202e}",
            r"controls\0\u{1b}\r\t\u{7f}\u{85}\u{9b}\u{202e}",
        ),
    ];
    let mut db = Db::new();
    for (i, (name, _)) in cases.iter().enumerate() {
        db.write(name, i as i64, 1.0).unwrap();
    }
    db.save(&path).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_shrunk"))
        .arg("stats")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.chars().all(|ch| ch == '\n' || !ch.is_control()));

    let reopened = Db::open(&path).unwrap();
    let summaries = reopened.summaries();
    for (i, (name, display_name)) in cases.iter().enumerate() {
        let column = format!("{display_name:<20} ");
        assert!(
            stdout.lines().any(|line| line.starts_with(&column)),
            "missing summary row for {display_name}"
        );
        assert!(summaries.iter().any(|summary| summary.name == *name));
        let query = Query::new(name, i64::MIN, i64::MAX);
        assert_eq!(
            reopened.query(&query).unwrap().points,
            [Point::new(i as i64, 1.0)]
        );
    }
}

#[test]
fn cli_exposes_buckets_rollups_deletion_and_event_time_retention() {
    use std::process::{Command, Output};

    fn run(path: &std::path::Path, command: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_shrunk"))
            .arg(command)
            .arg(path)
            .args(args)
            .output()
            .unwrap()
    }

    fn successful(output: Output) -> String {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    let files = Files::new();
    let path = files.db();
    successful(run(
        &path,
        "seed",
        &[
            "--series",
            "raw",
            "--pattern",
            "counter",
            "--points",
            "21",
            "--start",
            "-10",
            "--interval",
            "1",
            "--block-size",
            "4",
        ],
    ));
    let buckets = "timestamp,value\n-10,10\n0,10\n10,1\n";
    assert_eq!(
        successful(run(
            &path,
            "query",
            &["--series", "raw", "--agg", "count", "--every", "10", "--csv",]
        )),
        buckets
    );
    successful(run(
        &path,
        "rollup",
        &[
            "--series", "raw", "--target", "counts", "--every", "10", "--agg", "count",
        ],
    ));
    assert_eq!(
        successful(run(&path, "query", &["--series", "counts", "--csv"])),
        buckets
    );
    assert!(!run(
        &path,
        "rollup",
        &["--series", "raw", "--target", "counts", "--every", "10", "--agg", "count",]
    )
    .status
    .success());
    assert!(successful(run(
        &path,
        "delete",
        &["--series", "raw", "--from", "-5", "--to", "4",]
    ))
    .contains("deleted 10 points"));
    assert!(
        successful(run(&path, "retain", &["--now", "10", "--window", "5"]))
            .contains("retained timestamps >= 5")
    );
    assert_eq!(
        successful(run(&path, "query", &["--series", "raw", "--agg", "count"])),
        "6.000000\n"
    );
    assert_eq!(
        successful(run(&path, "query", &["--series", "counts", "--csv"])),
        "timestamp,value\n10,1\n"
    );
    assert!(!run(
        &path,
        "delete",
        &["--series", "raw", "--drop-series", "--from", "0"]
    )
    .status
    .success());
    successful(run(&path, "delete", &["--series", "raw", "--drop-series"]));
    assert!(!run(&path, "query", &["--series", "raw"]).status.success());
    assert!(!run(&path, "retain", &["--since", "5", "--window", "10"])
        .status
        .success());
    assert!(
        !run(&path, "query", &["--series", "counts", "--every", "10"])
            .status
            .success()
    );
    assert!(!run(
        &path,
        "query",
        &["--series", "counts", "--every", "10", "--agg", "count", "--gt", "0",]
    )
    .status
    .success());
}

#[test]
fn cli_aggregate_preserves_small_values_without_changing_common_format() {
    use std::process::{Command, Output};

    fn run(path: &std::path::Path, command: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_shrunk"))
            .arg(command)
            .arg(path)
            .args(args)
            .output()
            .unwrap()
    }

    fn successful(output: Output) -> String {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    let files = Files::new();
    let path = files.db();
    let csv = files.0.join("points.csv");
    fs::write(&csv, "0,0.000000125\n1,0.000000125\n2,1.25\n3,1.25\n").unwrap();
    successful(run(
        &path,
        "ingest",
        &["--series", "metric", "--file", csv.to_str().unwrap()],
    ));

    assert_eq!(
        successful(run(&path, "query", &["--series", "metric", "--agg", "avg"])),
        "0.6250000625000001\n"
    );
    assert_eq!(
        successful(run(
            &path,
            "query",
            &["--series", "metric", "--from", "2", "--agg", "avg"],
        )),
        "1.250000\n"
    );
    assert_eq!(
        successful(run(
            &path,
            "query",
            &["--series", "metric", "--from", "99", "--agg", "avg"],
        )),
        "null\n"
    );
}
