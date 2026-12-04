//! Executable stand-in for agent-facing rules that used to live only in
//! prose: codec IDs, format magic, the dependency ban, `unsafe` forbidden,
//! block overhead, workflow permissions, and Lean admission bans.
//!
//! `cargo test --test spec_contract` is the check. A failure is the rule.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use shrunk::{
    Codec, Db, BLOCK_HEADER_BYTES, BLOCK_RECORD_OVERHEAD, DEFAULT_BLOCK_POINTS,
    DOLPHIN_MIN_SKIP_RATE, FORMAT_MAGIC, FORMAT_VERSION, PREDICTOR_SAMPLE_POINTS,
    PREDICTOR_SCRATCH_BYTES,
};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read_repo(rel: &str) -> String {
    fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn files_with_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with_ext(&path, ext, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
}

fn has_unsafe_keyword(text: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = b"unsafe";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after = i + needle.len();
            let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[test]
fn core_crate_has_no_runtime_dependencies() {
    let toml = read_repo("Cargo.toml");
    assert!(
        !toml.lines().any(|line| line.trim() == "[dependencies]"),
        "the core crate is dependency-free; add a test here if that changes"
    );
    assert!(toml.contains("license = \"GPL-3.0-or-later\""));
    assert!(toml.contains("rust-version = \"1.89\""));
}

#[test]
fn unsafe_code_stays_forbidden() {
    for rel in ["Cargo.toml", "service/Cargo.toml"] {
        let toml = read_repo(rel);
        assert!(
            toml.contains("unsafe_code = \"forbid\""),
            "{rel} must forbid unsafe"
        );
        assert!(
            toml.contains("all = \"deny\""),
            "{rel} must deny clippy::all"
        );
        assert!(toml.contains("dbg_macro = \"deny\""), "{rel}");
        assert!(toml.contains("todo = \"deny\""), "{rel}");
        assert!(toml.contains("unimplemented = \"deny\""), "{rel}");
    }
    for dir in ["src", "service/src"] {
        let mut files = Vec::new();
        files_with_ext(&root().join(dir), "rs", &mut files);
        for path in files {
            let text = fs::read_to_string(&path).unwrap();
            assert!(
                !has_unsafe_keyword(&text),
                "{} contains an unsafe keyword",
                path.display()
            );
        }
    }
}

#[test]
fn format_magic_is_derived_from_version() {
    assert_eq!(FORMAT_VERSION, 3);
    assert_eq!(&FORMAT_MAGIC, b"SHRUNK03");
    assert_eq!(FORMAT_MAGIC[0..6], *b"SHRUNK");
    assert_eq!(FORMAT_MAGIC[6], b'0' + (FORMAT_VERSION / 10) as u8);
    assert_eq!(FORMAT_MAGIC[7], b'0' + (FORMAT_VERSION % 10) as u8);

    let mut files = Vec::new();
    files_with_ext(&root().join("src"), "rs", &mut files);
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("SHRUNK03") && !text.contains("SHRUNK01") && !text.contains("SHRUNK02"),
            "{} hardcodes a format magic; derive it from FORMAT_VERSION",
            path.display()
        );
    }
}

#[test]
fn codec_ids_are_never_renumbered() {
    let expected = [
        (0, Codec::Raw),
        (1, Codec::Gorilla),
        (2, Codec::Delta),
        (3, Codec::Rle),
        (4, Codec::GorillaRle),
        (5, Codec::Dolphin),
        (6, Codec::Predictor),
    ];
    assert_eq!(Codec::ALL, expected.map(|(_, codec)| codec));
    for (id, codec) in expected {
        assert_eq!(codec as u8, id);
        assert_eq!(Codec::from_u8(id), Some(codec));
    }
    assert_eq!(Codec::from_u8(7), None);
}

#[test]
fn block_overhead_and_gates_match_the_spec() {
    assert_eq!(BLOCK_HEADER_BYTES, 54);
    assert_eq!(BLOCK_RECORD_OVERHEAD, 58);
    assert_eq!(DEFAULT_BLOCK_POINTS, 1024);
    assert_eq!(DOLPHIN_MIN_SKIP_RATE, 0.08);
    assert_eq!(PREDICTOR_SAMPLE_POINTS, 128);
    assert_eq!(PREDICTOR_SCRATCH_BYTES, 64 * 1024);
}

#[test]
fn v3_snapshot_field_widths_match_the_spec() {
    let dir = std::env::temp_dir().join(format!("shrunk-spec-layout-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    let path = dir.join("layout.db");
    let mut db = Db::with_block_size(8);
    db.write("cpu", 10, 1.5).unwrap();
    db.save(&path).unwrap();
    let bytes = fs::read(&path).unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(&bytes[0..8], b"SHRUNK03");
    assert_eq!(u16::from_le_bytes(bytes[8..10].try_into().unwrap()), 3);
    assert_eq!(u16::from_le_bytes(bytes[10..12].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 8);
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 3);
    assert_eq!(&bytes[24..27], b"cpu");
    assert_eq!(u32::from_le_bytes(bytes[27..31].try_into().unwrap()), 1);

    let block = 31;
    assert!(Codec::from_u8(bytes[block]).is_some());
    assert_eq!(
        u32::from_le_bytes(bytes[block + 2..block + 6].try_into().unwrap()),
        1
    );
    assert_eq!(
        i64::from_le_bytes(bytes[block + 6..block + 14].try_into().unwrap()),
        10
    );
    assert_eq!(
        i64::from_le_bytes(bytes[block + 14..block + 22].try_into().unwrap()),
        10
    );
    let payload_len =
        u32::from_le_bytes(bytes[block + 46..block + 50].try_into().unwrap()) as usize;
    let payload_at = block + BLOCK_HEADER_BYTES;
    assert_eq!(bytes.len(), payload_at + payload_len + 4);
}

#[test]
fn legacy_v1_and_v2_snapshots_still_open() {
    for name in ["v1.shrunk", "v2.shrunk"] {
        let path = root().join("tests/fixtures").join(name);
        Db::open(&path).unwrap_or_else(|e| panic!("{name} must still open: {e}"));
    }
}

#[test]
fn service_token_compare_stays_constant_time() {
    let src = read_repo("service/src/main.rs");
    assert!(src.contains("use subtle::ConstantTimeEq;"));
    assert!(
        src.contains(".ct_eq("),
        "bearer token compare must use ct_eq"
    );
    assert!(read_repo("service/Cargo.toml").contains("subtle"));
    assert!(root().join("service/Cargo.lock").is_file());
}

#[test]
fn lean_sources_do_not_admit_sorry() {
    let mut files = Vec::new();
    files_with_ext(&root().join("proofs"), "lean", &mut files);
    assert!(!files.is_empty());
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        for (line_no, line) in text.lines().enumerate() {
            let code = line.split("--").next().unwrap_or("");
            for word in code.split_whitespace() {
                let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                assert!(
                    word != "sorry" && word != "admit",
                    "{}:{} admits a proof",
                    path.display(),
                    line_no + 1
                );
            }
        }
    }
}

#[test]
fn workflows_keep_read_only_contents_and_pinned_actions() {
    let mut files = Vec::new();
    files_with_ext(&root().join(".github/workflows"), "yml", &mut files);
    assert!(!files.is_empty());
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("contents: write"),
            "{} grants contents: write",
            path.display()
        );
        assert!(
            text.contains("contents: read") || text.contains("permissions: {}"),
            "{} has no contents permission",
            path.display()
        );
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("uses:") {
                let uses = rest.trim();
                assert!(
                    !uses.ends_with("@main")
                        && !uses.ends_with("@master")
                        && !uses.ends_with("@latest"),
                    "{} floats {}",
                    path.display(),
                    uses
                );
                assert!(
                    uses.contains('@'),
                    "{} has an unpinned action {}",
                    path.display(),
                    uses
                );
            }
        }
    }
}

#[test]
fn pull_request_title_script_matches_the_contributing_examples() {
    let script = root().join("scripts/check-pr-title.sh");
    let accept = [
        "feat: add Dolphin-inspired skip codec",
        "fix: reject duplicate timestamps in a batch",
        "perf: gate the predictor with a 128-point sample",
        "docs: split CLI and format details into docs/Info.md",
        "test: cover torn WAL tails",
        "chore: add a pull request template",
        "feat(codec): add a gated candidate",
    ];
    for title in accept {
        let status = Command::new("bash")
            .arg(&script)
            .arg(title)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "should accept {title:?}");
    }
    let reject = [
        "Add a codec",
        "feat:add a codec",
        "feature: add a codec",
        "feat: ",
        &"feat: ".repeat(20),
    ];
    for title in reject {
        let status = Command::new("bash")
            .arg(&script)
            .arg(title)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "should reject {title:?}");
    }
}
