//! Append-only write-ahead log for durable incremental appends.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use crate::crc::crc32;
use crate::db::{Error, Result};
use crate::Point;

const WAL_MAGIC: &[u8; 8] = b"SHRUNKWL";
const WAL_VERSION: u16 = 1;
pub(crate) const WAL_HEADER_BYTES: u64 = 16;
const RECORD_KIND_POINTS: u8 = 1;
const MAX_WAL_POINTS: usize = 16_000_000;
const MAX_WAL_RECORD_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WAL_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_SERIES_NAME: usize = 1024;

pub(crate) fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_os_string();
    name.push(".wal");
    PathBuf::from(name)
}

pub(crate) fn create_private(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path)
}

pub(crate) fn sync_parent_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let p = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(p)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[derive(Debug)]
pub(crate) struct Wal {
    file: File,
    path: PathBuf,
    created: bool,
    header_written: bool,
    block_size: usize,
    poisoned: bool,
}

impl Wal {
    pub(crate) fn ensure_healthy(&self) -> Result<()> {
        if self.poisoned {
            Err(std::io::Error::other("WAL poisoned; reopen").into())
        } else {
            Ok(())
        }
    }

    pub(crate) fn lock_writer(path: &Path) -> Result<(Self, u64)> {
        let (file, created) = match open_wal(path, true, true, true) {
            Ok(f) => (f, true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                (open_wal(path, true, false, true)?, false)
            }
            Err(e) => return Err(e.into()),
        };
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => Error::Locked("database locked".into()),
            std::fs::TryLockError::Error(io) => io.into(),
        })?;
        let len = file.metadata()?.len();
        if len > MAX_WAL_BYTES {
            return Err(Error::Limit("WAL exceeds limit".into()));
        }
        let wal = Self {
            file,
            path: path.into(),
            created,
            header_written: true,
            block_size: 0,
            poisoned: false,
        };
        Ok((wal, len))
    }

    pub(crate) fn recover<F>(
        &mut self,
        len: u64,
        expected: Option<usize>,
        apply: &mut F,
    ) -> Result<usize>
    where
        F: FnMut(usize, &str, &[Point]) -> Result<()>,
    {
        let bs = if len < WAL_HEADER_BYTES {
            let bs = expected.ok_or_else(|| Error::InvalidInput("missing block size".into()))?;
            self.file.set_len(0)?;
            self.file.write_all(&header_bytes(bs))?;
            self.file.sync_data()?;
            bs
        } else {
            let bs = read_header(&mut self.file)?;
            if expected.is_some_and(|e| e != bs) {
                return Err(Error::Format("WAL block size mismatch".into()));
            }
            let valid = scan_records(&mut self.file, len, &mut |s, p| apply(bs, s, p))?;
            if valid != len {
                preserve_torn(&self.path, &self.file, valid, len)?;
                self.file.set_len(valid)?;
                self.file.sync_data()?;
            }
            bs
        };
        if self.created {
            sync_parent_dir(&self.path)?;
        }
        self.block_size = bs;
        Ok(bs)
    }

    pub fn append(&mut self, series: &str, pts: &[Point]) -> Result<()> {
        self.ensure_healthy()?;
        if pts.is_empty() {
            return Ok(());
        }
        let plen = checked_len(series.len(), pts.len())?;
        if !self.header_written {
            let old = self.file.metadata()?.len();
            self.write_synced(&header_bytes(self.block_size), old)?;
            self.header_written = true;
        }
        let mut rec = Vec::with_capacity(plen + 8);
        rec.extend_from_slice(&(plen as u32).to_le_bytes());
        rec.push(RECORD_KIND_POINTS);
        rec.extend_from_slice(&(series.len() as u32).to_le_bytes());
        rec.extend_from_slice(&(pts.len() as u32).to_le_bytes());
        rec.extend_from_slice(series.as_bytes());
        for p in pts {
            rec.extend_from_slice(&p.ts.to_le_bytes());
            rec.extend_from_slice(&p.value.to_bits().to_le_bytes());
        }
        rec.extend_from_slice(&crc32(&rec[4..]).to_le_bytes());
        let old = self.file.metadata()?.len();
        if old.saturating_add(rec.len() as u64) > MAX_WAL_BYTES {
            return Err(Error::Limit("WAL limit".into()));
        }
        self.write_synced(&rec, old)
    }

    pub fn truncate(&mut self) -> Result<()> {
        self.ensure_healthy()?;
        let res = self.file.set_len(0).and_then(|()| {
            self.header_written = false;
            self.file.sync_all()
        });
        if let Err(err) = res {
            self.poisoned = true;
            return Err(err.into());
        }
        Ok(())
    }

    fn write_synced(&mut self, bytes: &[u8], old: u64) -> Result<()> {
        if let Err(err) = self
            .file
            .write_all(bytes)
            .and_then(|()| self.file.sync_data())
        {
            if self
                .file
                .set_len(old)
                .and_then(|()| self.file.sync_data())
                .is_err()
            {
                self.poisoned = true;
            }
            return Err(err.into());
        }
        Ok(())
    }
}

fn header_bytes(bs: usize) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(WAL_MAGIC);
    h[8..10].copy_from_slice(&WAL_VERSION.to_le_bytes());
    h[12..16].copy_from_slice(&(bs as u32).to_le_bytes());
    h
}

#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
const LINUX_O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
const LINUX_O_NOFOLLOW: i32 = 0o400000;

fn open_wal(path: &Path, writable: bool, create_new: bool, append: bool) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(writable).append(append);
    if create_new {
        opts.create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    opts.custom_flags(LINUX_O_NOFOLLOW);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    opts.custom_flags(0x100);
    let file = opts.open(path)?;
    let (pm, fm) = (std::fs::symlink_metadata(path)?, file.metadata()?);
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid WAL path");
    if !fm.file_type().is_file() || pm.file_type().is_symlink() {
        return Err(bad());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if pm.dev() != fm.dev() || pm.ino() != fm.ino() {
            return Err(bad());
        }
    }
    Ok(file)
}

fn preserve_torn(path: &Path, file: &File, valid: u64, len: u64) -> Result<()> {
    let mut reader = file.try_clone()?;
    reader.seek(SeekFrom::Start(valid))?;
    let mut n = 0u64;
    let (torn, mut out) = loop {
        let mut name = path.as_os_str().to_os_string();
        name.push(if n == 0 {
            ".torn".into()
        } else {
            format!(".torn.{n}")
        });
        let cand = PathBuf::from(name);
        match create_private(&cand) {
            Ok(f) => break (cand, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    if std::io::copy(&mut reader.take(len - valid), &mut out)? != len - valid {
        return Err(Error::Format("WAL changed during torn backup".into()));
    }
    out.sync_all()?;
    sync_parent_dir(&torn)
}

fn u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

fn read_header(file: &mut File) -> Result<usize> {
    file.seek(SeekFrom::Start(0))?;
    let mut h = [0u8; 16];
    file.read_exact(&mut h)?;
    let (ver, flags, bs) = (
        u16::from_le_bytes([h[8], h[9]]),
        u16::from_le_bytes([h[10], h[11]]),
        u32_le(&h[12..]) as usize,
    );
    if &h[..8] != WAL_MAGIC
        || ver != WAL_VERSION
        || flags != 0
        || !(1..=crate::block::MAX_BLOCK_POINTS as usize).contains(&bs)
    {
        return Err(Error::Format("invalid WAL header".into()));
    }
    Ok(bs)
}

pub(crate) fn replay<F>(
    path: &Path,
    expected_bs: Option<usize>,
    apply: &mut F,
) -> Result<Option<usize>>
where
    F: FnMut(usize, &str, &[Point]) -> Result<()>,
{
    let mut f = open_wal(path, false, false, false)?;
    let len = f.metadata()?.len();
    if len > MAX_WAL_BYTES {
        return Err(Error::Limit("WAL exceeds limit".into()));
    }
    if len < WAL_HEADER_BYTES {
        return Ok(None);
    }
    let bs = read_header(&mut f)?;
    if expected_bs.is_some_and(|e| e != bs) {
        return Err(Error::Format("WAL block size mismatch".into()));
    }
    scan_records(&mut f, len, &mut |s, p| apply(bs, s, p))?;
    Ok(Some(bs))
}

fn read_record_at(file: &mut File, at: u64, len: u64) -> Result<Option<(u64, String, Vec<Point>)>> {
    if at + 8 > len {
        return Ok(None);
    }
    let mut hdr = [0u8; 13];
    file.seek(SeekFrom::Start(at))?;
    if at + 13 > len {
        return Ok(None);
    }
    file.read_exact(&mut hdr)?;
    let (rlen, kind, nl, cnt) = (
        u32_le(&hdr[0..]) as u64,
        hdr[4],
        u32_le(&hdr[5..]) as usize,
        u32_le(&hdr[9..]) as usize,
    );
    if kind != RECORD_KIND_POINTS
        || rlen > MAX_WAL_RECORD_BYTES
        || rlen + 8 > len - at
        || checked_len(nl, cnt).ok() != Some(rlen as usize)
    {
        return Ok(None);
    }
    let mut pl = vec![0u8; rlen as usize];
    pl[..9].copy_from_slice(&hdr[4..13]);
    file.read_exact(&mut pl[9..])?;
    let mut crc = [0u8; 4];
    file.read_exact(&mut crc)?;
    if crc32(&pl) != u32::from_le_bytes(crc) {
        return Ok(None);
    }
    let Ok(series) = String::from_utf8(pl[9..9 + nl].to_vec()) else {
        return Ok(None);
    };
    let pts = pl[9 + nl..]
        .as_chunks::<16>()
        .0
        .iter()
        .map(|c| Point {
            ts: i64::from_le_bytes(c[..8].try_into().unwrap()),
            value: f64::from_bits(u64::from_le_bytes(c[8..].try_into().unwrap())),
        })
        .collect();
    Ok(Some((rlen + 8, series, pts)))
}

fn scan_records<F>(file: &mut File, len: u64, apply: &mut F) -> Result<u64>
where
    F: FnMut(&str, &[Point]) -> Result<()>,
{
    let mut pos = WAL_HEADER_BYTES;
    while pos + 4 <= len {
        match read_record_at(file, pos, len)? {
            Some((adv, series, pts)) => {
                apply(&series, &pts)?;
                pos += adv;
            }
            None => {
                if suffix_has_valid(file, pos + 1, len)? {
                    return Err(Error::Format(format!("WAL corruption at byte {pos}")));
                }
                break;
            }
        }
    }
    Ok(pos)
}

fn suffix_has_valid(file: &mut File, start: u64, len: u64) -> Result<bool> {
    const CHUNK: usize = 64 * 1024;
    let (mut probed, mut pos, mut buf) = (0u64, start, vec![0u8; CHUNK + 12]);
    while pos + 13 <= len {
        let n = ((len - pos) as usize).min(buf.len());
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buf[..n])?;
        let scan = n.saturating_sub(12).min(CHUNK);
        for off in 0..scan {
            let (at, rlen) = (pos + off as u64, u32_le(&buf[off..]) as u64);
            if buf[off + 4] != RECORD_KIND_POINTS
                || !(9..=MAX_WAL_RECORD_BYTES).contains(&rlen)
                || rlen + 8 > len - at
            {
                continue;
            }
            probed = probed.saturating_add(rlen + 8);
            if probed > MAX_WAL_BYTES {
                return Err(Error::Limit("WAL resync budget exceeded".into()));
            }
            if read_record_at(file, at, len)?.is_some() {
                return Ok(true);
            }
        }
        pos += scan as u64;
    }
    Ok(false)
}

fn checked_len(nl: usize, cnt: usize) -> Result<usize> {
    if nl > MAX_SERIES_NAME || cnt > MAX_WAL_POINTS {
        return Err(Error::Format("WAL limits exceeded".into()));
    }
    let len = 9usize
        .checked_add(nl)
        .and_then(|n| n.checked_add(cnt.checked_mul(16)?))
        .ok_or_else(|| Error::Format("WAL size overflow".into()))?;
    if len as u64 > MAX_WAL_RECORD_BYTES || len > u32::MAX as usize {
        return Err(Error::Format("WAL record too large".into()));
    }
    Ok(len)
}
