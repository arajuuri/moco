//! Working-tree snapshots for undo and diffs.
//!
//! A snapshot is a content-addressed manifest: every non-ignored file of a directory with its SHA-256 and mode,
//! file contents stored once as blobs. Capturing walks the tree (honoring `.gitignore` files at every level, skipping
//! `.git`, `node_modules` and tagged cache directories such as Cargo's `target/`, see `heavy_dir`) and re-hashes only
//! files whose size, mtime or ctime changed since the previous snapshot (see `racy` for files changed too close to a
//! capture to be trusted on their timestamps). The walk only stats files and checks the budget (`max_files`,
//! `max_total_bytes`) before anything is read or stored, so a directory that is too big to snapshot (a home directory,
//! a folder of repositories with their build trees, #23) fails in the time a stat walk takes, without writing blobs.
//! A capture can be cancelled between files (`capture_cancellable`). Restoring writes back changed
//! files and deletes files that did not exist; ignored files are never touched. Self-contained: no `git` needed.
use crate::compat::*;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapError {
    /// More files than `max_files`: probably not a project directory (a home directory, a build tree).
    TooManyFiles(usize),
    /// The files to snapshot add up to more than `max_total_bytes`.
    TooManyBytes(u64),
    /// The capture was cancelled (the run was interrupted).
    Cancelled,
    Missing(String),
    Io(String),
}

impl std::fmt::Display for SnapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapError::TooManyFiles(n) => write!(f, "more than {n} files; snapshots are skipped for this directory"),
            SnapError::TooManyBytes(n) => write!(f, "more than {} MiB of files; snapshots are skipped for this directory", n / (1024 * 1024)),
            SnapError::Cancelled => f.write_str("snapshot cancelled"),
            SnapError::Missing(m) => write!(f, "snapshot data missing: {m}"),
            SnapError::Io(m) => write!(f, "{m}"),
        }
    }
}

impl From<std::io::Error> for SnapError {
    fn from(e: std::io::Error) -> Self {
        SnapError::Io(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub hash: String,
    pub size: u64,
    pub mode: u32,
    /// Modification time hint (ns since epoch) so unchanged files are not re-read.
    #[serde(default)]
    pub mtime_ns: u64,
    /// Status-change time (ns since epoch). Nonzero only when the file's size, mtime and ctime can be trusted as a
    /// cache key by the next capture; 0 when the file changed too close to this capture (`racy`) or the manifest
    /// predates this field, so the next capture re-reads it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ctime_ns: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What a capture compares to tell that a file is unchanged without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    mtime_ns: u64,
    ctime_ns: u64,
}

const NS: u64 = 1_000_000_000;
/// How long after a whole-second timestamp another write can still get the same one (HFS+ and ext3 keep whole
/// seconds, FAT two).
const COARSE_WINDOW_NS: u64 = 2 * NS;
/// The same for sub-second timestamps: covers kernels that stamp files from a coarse clock (up to a 10 ms tick behind)
/// and 10 ms (exFAT) timestamps.
const FINE_WINDOW_NS: u64 = 100_000_000;

/// Seconds and nanoseconds since the epoch as ns; 0 (unknown) if before the epoch or out of range.
fn epoch_ns(secs: i64, nsec: i64) -> u64 {
    u64::try_from(secs).ok().and_then(|s| s.checked_mul(NS)).and_then(|n| n.checked_add(u64::try_from(nsec).ok()?)).unwrap_or(0)
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Stamp {
        Stamp { size: meta.len(), mtime_ns: epoch_ns(meta.mtime(), meta.mtime_nsec()), ctime_ns: epoch_ns(meta.ctime(), meta.ctime_nsec()) }
    }
}

/// Whether a file stat'ed by a capture that started at `start_ns` could still be written again without its stamp
/// changing ("racily clean", as git calls it). On a filesystem with whole-second timestamps (HFS+) an edit that keeps the
/// size and lands in the same second as the capture leaves size, mtime and ctime as they were, so such a file must not
/// be trusted on its stamp: the next capture re-reads it. ctime is used as well as mtime because nothing but a real change
/// sets it (`touch -d`, `cp -p` and `tar` set mtime back, not ctime), so a stamp that is not racy can only repeat if the
/// file is not written again. Whether timestamps are whole seconds is judged from the timestamp itself (a sub-second
/// filesystem gives a whole second once in 10^9 files, which only costs that file a re-read).
fn racy(st: &Stamp, start_ns: u64) -> bool {
    let t = st.mtime_ns.max(st.ctime_ns);
    let window = if t % NS == 0 { COARSE_WINDOW_NS } else { FINE_WINDOW_NS };
    st.mtime_ns == 0 || st.ctime_ns == 0 || start_ns < t.saturating_add(window)
}

fn now_ns() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// Why a file is not part of a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    TooLarge,
    Unreadable,
    NoMetadata,
    NotUtf8,
}

impl std::fmt::Display for SkipReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SkipReason::TooLarge => "too large to snapshot",
            SkipReason::Unreadable => "unreadable",
            SkipReason::NoMetadata => "metadata unavailable",
            SkipReason::NotUtf8 => "path is not valid UTF-8",
        })
    }
}

/// A file capture could not record. `size` and `mtime_ns` (0 if unknown) tell whether it changed between snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: String,
    pub reason: SkipReason,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ns: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub files: BTreeMap<String, Entry>,
    /// Files that exist but are not in `files`, so restore can neither revert nor delete them.
    #[serde(default)]
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub status: Status,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
    /// Unified diff text (empty for binary files).
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RestoreReport {
    pub restored: Vec<String>,
    pub deleted: Vec<String>,
    /// Files that changed (or were created or deleted) but are not covered by the snapshot, so were not restored.
    pub skipped: Vec<Skipped>,
    /// Snapshot of the state before the restore, so it can be undone.
    pub before: String,
}

pub struct Snapshots {
    root: PathBuf,
    /// More regular files than this (stored or skipped) and the capture fails before reading any of them.
    pub max_files: usize,
    /// Larger files are not stored, only listed as skipped.
    pub max_file_bytes: u64,
    /// The files to store may add up to this much; more and the capture fails before reading any of them.
    pub max_total_bytes: u64,
    /// Prune never deletes blobs (or temp files) modified more recently than this, so it cannot remove the blobs
    /// of a capture in another process that has not written its manifest yet.
    pub blob_grace: Duration,
    /// Tests: (capture start, mtime and ctime of every file), to simulate a filesystem with whole-second timestamps.
    #[cfg(test)]
    fake_times: Option<(u64, u64)>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Temp name unique per process and per call, so threads (a session and a background subagent share one store)
/// never write the same temp file.
fn tmp_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".moco-tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    path.with_file_name(name)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = tmp_path(path);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write a content-addressed file (blob or manifest). If the write fails but the content is already there
/// (another writer got there first), that is success. Mode 0600: a snapshot holds whatever is in the working tree,
/// `.env` files included.
fn write_addressed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match crate::auth::write_private(path, bytes) {
        Err(e) if !path.exists() => Err(e),
        _ => Ok(()),
    }
}

/// Set a file's mtime to now so prune treats it as recently used. False if the file is gone.
fn touch(path: &Path) -> bool {
    std::fs::File::options().write(true).open(path).and_then(|f| f.set_modified(SystemTime::now())).is_ok()
}

/// Directories a capture never enters even when no `.gitignore` covers them: `node_modules`, and cache directories
/// tagged with a `CACHEDIR.TAG` file (https://bford.info/cachedir/), which Cargo writes into every `target/`. Both are
/// regenerated build output, can hold gigabytes and are almost always ignored in a repository anyway; when a session runs
/// in a folder above several repositories (#23), nothing else keeps them out.
fn heavy_dir(path: &Path) -> bool {
    use std::io::Read;
    const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    if path.file_name().is_some_and(|n| n == "node_modules") {
        return true;
    }
    let mut head = [0u8; SIGNATURE.len()];
    std::fs::File::open(path.join("CACHEDIR.TAG")).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == SIGNATURE
}

fn is_binary(b: &[u8]) -> bool {
    b[..b.len().min(8192)].contains(&0) || std::str::from_utf8(b).is_err()
}

/// Relative path from a manifest is only ever used if it stays inside the directory.
fn safe_rel(p: &str) -> bool {
    !p.is_empty() && Path::new(p).components().all(|c| matches!(c, Component::Normal(_)))
}

/// Refuse to touch `rel` under `dir` if a parent directory component is a symlink (it could lead outside `dir`).
/// Missing components are fine: they will be created as real directories.
fn check_parents(dir: &Path, rel: &str) -> Result<(), SnapError> {
    let mut cur = dir.to_path_buf();
    let comps: Vec<_> = Path::new(rel).components().collect();
    for c in &comps[..comps.len().saturating_sub(1)] {
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(SnapError::Io(format!("refusing to restore {rel}: {} is now a symlink", cur.strip_prefix(dir).unwrap_or(&cur).display())));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

impl Snapshots {
    pub fn new(root: PathBuf) -> Self {
        Snapshots {
            root,
            max_files: 50_000,
            max_file_bytes: 2 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            blob_grace: Duration::from_secs(3600),
            #[cfg(test)]
            fake_times: None,
        }
    }

    fn blob_path(&self, hash: &str) -> PathBuf {
        self.root.join("blobs").join(&hash[..2]).join(&hash[2..])
    }

    fn manifest_path(&self, id: &str) -> PathBuf {
        self.root.join("manifests").join(format!("{id}.json"))
    }

    pub fn manifest(&self, id: &str) -> Result<Manifest, SnapError> {
        let text = std::fs::read_to_string(self.manifest_path(id)).map_err(|_| SnapError::Missing(format!("snapshot {id}")))?;
        serde_json::from_str(&text).map_err(|e| SnapError::Io(format!("snapshot {id}: {e}")))
    }

    /// Like `manifest`, and marks it as recently used.
    fn manifest_in_use(&self, id: &str) -> Result<Manifest, SnapError> {
        let m = self.manifest(id)?;
        touch(&self.manifest_path(id));
        Ok(m)
    }

    fn blob(&self, hash: &str) -> Result<Vec<u8>, SnapError> {
        std::fs::read(self.blob_path(hash)).map_err(|_| SnapError::Missing(format!("file content {}", &hash[..12])))
    }

    /// The content and metadata of the regular file at the symlink-free `path`, or `None` if it cannot be read or a
    /// symlink is found on the way. `open_dir` keeps the folder of the previous file open for the next one.
    fn read_nofollow(&self, path: &Path, open_dir: &mut Option<crate::nofollow::Dir>) -> Option<(Vec<u8>, std::fs::Metadata)> {
        use std::io::Read;
        let (parent, name) = (path.parent()?, path.file_name()?);
        if open_dir.as_ref().map(|d| d.path()) != Some(parent) {
            *open_dir = None;
            *open_dir = Some(crate::nofollow::Dir::open(parent).ok()?);
        }
        let (mut file, meta) = open_dir.as_ref()?.open_read(name).ok()?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.read_to_end(&mut bytes).ok()?;
        Some((bytes, meta))
    }

    /// Snapshot `dir` as it is now. `prev` (an earlier snapshot of the same directory) lets unchanged files skip hashing.
    pub fn capture(&self, dir: &Path, prev_id: Option<&str>) -> Result<String, SnapError> {
        self.capture_cancellable(dir, prev_id, &AtomicBool::new(false))
    }

    /// `capture` that gives up with `SnapError::Cancelled` soon after `cancel` is set. Blobs already written stay until
    /// prune removes them (nothing refers to them).
    pub fn capture_cancellable(&self, dir: &Path, prev_id: Option<&str>, cancel: &AtomicBool) -> Result<String, SnapError> {
        // Taken before anything is read, so an entry judged settled (`racy`) was settled before its file was read.
        #[allow(unused_mut)]
        let mut start_ns = now_ns();
        #[cfg(test)]
        if let Some((start, _)) = self.fake_times {
            start_ns = start;
        }
        // Using a snapshot counts as use: a resumed old session keeps its manifests from being pruned by age.
        let prev = prev_id.and_then(|p| self.manifest_in_use(p).ok()).unwrap_or_default();
        let mut files = BTreeMap::new();
        let mut skipped: Vec<Skipped> = vec![];
        let stamp = |meta: &std::fs::Metadata| {
            #[allow(unused_mut)]
            let mut st = Stamp::of(meta);
            #[cfg(test)]
            if let Some((_, t)) = self.fake_times {
                (st.mtime_ns, st.ctime_ns) = (t, t);
            }
            st
        };
        // Files are read by their symlink-free name, through folders opened without following symlinks.
        let real_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut open_dir = None;
        let in_git_repo = real_dir.ancestors().any(|a| a.join(".git").exists());
        let walker = WalkBuilder::new(dir)
            .hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .parents(in_git_repo)
            .require_git(false)
            .follow_links(false)
            .filter_entry(|e| e.file_name() != ".git" && !(e.file_type().is_some_and(|t| t.is_dir()) && e.depth() > 0 && heavy_dir(e.path())))
            .build();
        // First only stat, so a tree over the budget is refused before any file is read or any blob written.
        let (mut seen, mut total) = (0usize, 0u64);
        let mut found: Vec<(String, std::fs::Metadata)> = vec![];
        for entry in walker.filter_map(|e| e.ok()) {
            if cancel.load(Ordering::Relaxed) {
                return Err(SnapError::Cancelled);
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            seen += 1;
            if seen > self.max_files {
                return Err(SnapError::TooManyFiles(self.max_files));
            }
            let Ok(rel) = entry.path().strip_prefix(dir) else { continue };
            let Some(rel) = rel.to_str().map(String::from) else {
                skipped.push(Skipped { path: rel.to_string_lossy().into_owned(), reason: SkipReason::NotUtf8, size: 0, mtime_ns: 0 });
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                skipped.push(Skipped { path: rel, reason: SkipReason::NoMetadata, size: 0, mtime_ns: 0 });
                continue;
            };
            if meta.len() > self.max_file_bytes {
                let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
                skipped.push(Skipped { path: rel, reason: SkipReason::TooLarge, size: meta.len(), mtime_ns });
                continue;
            }
            total += meta.len();
            if total > self.max_total_bytes {
                return Err(SnapError::TooManyBytes(self.max_total_bytes));
            }
            found.push((rel, meta));
        }
        for (rel, meta) in found {
            if cancel.load(Ordering::Relaxed) {
                return Err(SnapError::Cancelled);
            }
            let st = stamp(&meta);
            // Only entries recorded as settled (nonzero ctime) are trusted, so an old manifest's entries are re-read once.
            let cached = prev.files.get(&rel).filter(|e| e.ctime_ns != 0 && Stamp { size: e.size, mtime_ns: e.mtime_ns, ctime_ns: e.ctime_ns } == st);
            // A cached entry's blob is not stat'ed: `prev` was just marked in use, so prune keeps the blobs it refers to.
            let (hash, meta, st) = match cached {
                Some(e) => (e.hash.clone(), meta, st),
                None => {
                    // The walk saw a regular file. It is opened without following a symlink swapped in since (at the
                    // file or a folder above it), and recorded as the file actually read (archive#165).
                    crate::nofollow::between_check_and_use();
                    let Some((bytes, meta)) = self.read_nofollow(&real_dir.join(&rel), &mut open_dir) else {
                        skipped.push(Skipped { path: rel, reason: SkipReason::Unreadable, size: meta.len(), mtime_ns: st.mtime_ns });
                        continue;
                    };
                    let h = sha(&bytes);
                    let bp = self.blob_path(&h);
                    // An existing blob is refreshed so a concurrent prune cannot take it before our manifest lands.
                    if !touch(&bp) {
                        write_addressed(&bp, &bytes)?;
                    }
                    let st = stamp(&meta);
                    (h, meta, st)
                }
            };
            let (mtime_ns, mode) = (st.mtime_ns, meta.permissions().mode() & 0o777);
            let ctime_ns = if racy(&st, start_ns) { 0 } else { st.ctime_ns };
            files.insert(rel, Entry { hash, size: st.size, mode, mtime_ns, ctime_ns });
        }
        let mut hasher = Sha256::new();
        let mut line = String::new();
        for (p, e) in &files {
            line.clear();
            let _ = writeln!(line, "{p}\0{}\0{:o}", e.hash, e.mode);
            hasher.update(line.as_bytes());
        }
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        for s in &skipped {
            line.clear();
            let _ = writeln!(line, "skipped\0{}\0{:?}\0{}\0{}", s.path, s.reason, s.size, s.mtime_ns);
            hasher.update(line.as_bytes());
        }
        let id = hex(&hasher.finalize());
        // The id is content-addressed: an existing manifest has the same content, so it is only marked as recently used.
        // The exception is the cache hints of the snapshot just compared against: when they changed (a racy file has
        // settled, a file was touched, an old manifest without ctimes), it is rewritten so the next capture need not
        // re-read those files again. Every version is correct for the same content, so a concurrent reader is unaffected.
        let mp = self.manifest_path(&id);
        let better_hints = prev_id == Some(id.as_str()) && prev.files != files;
        if better_hints || !touch(&mp) {
            let manifest = Manifest { files, skipped };
            write_addressed(&mp, serde_json::to_string(&manifest).map_err(|e| SnapError::Io(e.to_string()))?.as_bytes())?;
        }
        Ok(id)
    }

    /// Files that differ between two snapshots, with unified diffs.
    pub fn diff(&self, from: &str, to: &str) -> Result<Vec<FileDiff>, SnapError> {
        let (a, b) = (self.manifest_in_use(from)?, self.manifest_in_use(to)?);
        let mut paths: Vec<&String> = a.files.keys().chain(b.files.keys()).collect();
        paths.sort();
        paths.dedup();
        let mut out = vec![];
        for p in paths {
            let (ea, eb) = (a.files.get(p), b.files.get(p));
            if let (Some(x), Some(y)) = (ea, eb) {
                if x.hash == y.hash {
                    continue; // a mode-only change is not shown as a content diff
                }
            }
            let old = ea.map(|e| self.blob(&e.hash)).transpose()?.unwrap_or_default();
            let new = eb.map(|e| self.blob(&e.hash)).transpose()?.unwrap_or_default();
            let status = match (ea, eb) {
                (None, _) => Status::Added,
                (_, None) => Status::Deleted,
                _ => Status::Modified,
            };
            if is_binary(&old) || is_binary(&new) {
                out.push(FileDiff { path: p.clone(), status, additions: 0, deletions: 0, binary: true, patch: String::new() });
                continue;
            }
            let (old, new) = (String::from_utf8_lossy(&old).into_owned(), String::from_utf8_lossy(&new).into_owned());
            let diff = similar::TextDiff::from_lines(&old, &new);
            let (mut additions, mut deletions) = (0, 0);
            for c in diff.iter_all_changes() {
                match c.tag() {
                    similar::ChangeTag::Insert => additions += 1,
                    similar::ChangeTag::Delete => deletions += 1,
                    similar::ChangeTag::Equal => {}
                }
            }
            let (la, lb) = (if ea.is_some() { format!("a/{p}") } else { "/dev/null".into() }, if eb.is_some() { format!("b/{p}") } else { "/dev/null".into() });
            let patch = diff.unified_diff().context_radius(3).header(&la, &lb).to_string();
            out.push(FileDiff { path: p.clone(), status, additions, deletions, binary: false, patch });
        }
        Ok(out)
    }

    /// Make `dir` match snapshot `id`. The current state is captured first (`before`) so the restore can be undone.
    /// `hint` is a recent snapshot of the directory, used to avoid re-hashing unchanged files.
    pub fn restore(&self, dir: &Path, id: &str, hint: Option<&str>) -> Result<RestoreReport, SnapError> {
        let target = self.manifest_in_use(id)?;
        if let Some(bad) = target.files.keys().find(|p| !safe_rel(p)) {
            return Err(SnapError::Io(format!("refusing to restore unsafe path {bad:?}")));
        }
        let before = self.capture(dir, hint)?;
        let current = self.manifest(&before)?;
        let mut report = RestoreReport { before, ..Default::default() };
        // Files the snapshot cannot speak for: present now but not in the target, or in the target but gone/changed now.
        let same = |a: &Skipped, b: &Skipped| a.path == b.path && a.size == b.size && a.mtime_ns == b.mtime_ns;
        report.skipped.extend(current.skipped.iter().filter(|c| !target.skipped.iter().any(|t| same(c, t))).cloned());
        report.skipped.extend(target.skipped.iter().filter(|t| !current.skipped.iter().any(|c| same(c, t))).cloned());
        report.skipped.sort_by(|a, b| a.path.cmp(&b.path));
        // Check everything before touching anything, so a refusal leaves the tree as it was.
        let to_write: Vec<(&String, &Entry)> = target.files.iter().filter(|(p, e)| !current.files.get(*p).is_some_and(|c| c.hash == e.hash && c.mode == e.mode)).collect();
        let to_delete: Vec<&String> = current.files.keys().filter(|p| !target.files.contains_key(*p) && safe_rel(p)).collect();
        for p in to_write.iter().map(|(p, _)| *p).chain(to_delete.iter().copied()) {
            check_parents(dir, p)?;
        }
        for (p, _) in &to_write {
            let dest = dir.join(p);
            if let Ok(m) = std::fs::symlink_metadata(&dest) {
                if m.is_dir() {
                    return Err(SnapError::Io(format!("{p} is a directory now; cannot restore the file")));
                }
                if m.file_type().is_symlink() && dest.is_dir() {
                    return Err(SnapError::Io(format!("{p} is now a symlink to a directory; cannot restore the file")));
                }
            }
        }
        for (p, e) in to_write {
            let bytes = self.blob(&e.hash)?;
            let dest = dir.join(p);
            write_atomic(&dest, &bytes)?;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(e.mode))?;
            report.restored.push(p.clone());
        }
        for p in to_delete {
            let path = dir.join(p);
            if std::fs::remove_file(&path).is_ok() {
                report.deleted.push(p.clone());
                // Drop directories this emptied, but never the root.
                let mut parent = path.parent();
                while let Some(d) = parent.filter(|d| *d != dir && d.starts_with(dir)) {
                    if std::fs::remove_dir(d).is_err() {
                        break;
                    }
                    parent = d.parent();
                }
            }
        }
        Ok(report)
    }

    /// Delete snapshots older than `max_age` that are not in `keep`, then blobs no remaining snapshot refers to.
    /// Blobs modified within `blob_grace` are kept even if unreferenced (they may belong to a capture in progress).
    /// Returns (manifests removed, blobs removed).
    pub fn prune(&self, keep: &HashSet<String>, max_age: Duration) -> (usize, usize) {
        let mut removed_manifests = 0;
        let mut live: HashSet<String> = HashSet::new();
        if let Ok(rd) = std::fs::read_dir(self.root.join("manifests")) {
            for e in rd.filter_map(|e| e.ok()) {
                let id = e.file_name().to_string_lossy().trim_end_matches(".json").to_string();
                let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age > max_age);
                if old && !keep.contains(&id) && std::fs::remove_file(e.path()).is_ok() {
                    removed_manifests += 1;
                    continue;
                }
                if let Ok(m) = self.manifest(&id) {
                    live.extend(m.files.into_values().map(|f| f.hash));
                }
            }
        }
        let mut removed_blobs = 0;
        if let Ok(shards) = std::fs::read_dir(self.root.join("blobs")) {
            for shard in shards.filter_map(|e| e.ok()) {
                let prefix = shard.file_name().to_string_lossy().to_string();
                if let Ok(blobs) = std::fs::read_dir(shard.path()) {
                    for b in blobs.filter_map(|e| e.ok()) {
                        let hash = format!("{prefix}{}", b.file_name().to_string_lossy());
                        let fresh = b.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_none_or(|age| age < self.blob_grace);
                        if !fresh && !live.contains(&hash) && std::fs::remove_file(b.path()).is_ok() {
                            removed_blobs += 1;
                        }
                    }
                }
                let _ = std::fs::remove_dir(shard.path());
            }
        }
        (removed_manifests, removed_blobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree {
        root: PathBuf,
        snaps: Snapshots,
    }
    impl Tree {
        fn new() -> Self {
            let root = std::env::temp_dir().join(crate::id::new_id("moco-snap"));
            std::fs::create_dir_all(root.join("work")).unwrap();
            let snaps = Snapshots::new(root.join("store"));
            Tree { root, snaps }
        }
        fn dir(&self) -> PathBuf {
            self.root.join("work")
        }
        fn put(&self, rel: &str, content: &str) {
            let p = self.dir().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        fn read(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.dir().join(rel)).ok()
        }
        fn cap(&self, prev: Option<&str>) -> String {
            self.snaps.capture(&self.dir(), prev).unwrap()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn same_content_same_id_and_changes_change_it() {
        let t = Tree::new();
        t.put("a.txt", "one");
        t.put("sub/b.txt", "two");
        let s1 = t.cap(None);
        assert_eq!(t.cap(Some(&s1)), s1, "unchanged tree, same id (with or without the hash cache)");
        assert_eq!(t.cap(None), s1);
        t.put("a.txt", "ONE");
        let s2 = t.cap(Some(&s1));
        assert_ne!(s1, s2);
        let m = t.snaps.manifest(&s2).unwrap();
        assert_eq!(m.files.keys().collect::<Vec<_>>(), ["a.txt", "sub/b.txt"]);
        assert_eq!(m.files["a.txt"].size, 3);
    }

    #[test]
    fn same_size_edit_with_a_new_mtime_is_noticed() {
        let t = Tree::new();
        t.put("a.txt", "aaa");
        let s1 = t.cap(None);
        std::thread::sleep(Duration::from_millis(20));
        t.put("a.txt", "bbb"); // same size
        assert_ne!(t.cap(Some(&s1)), s1, "mtime differs, so the file is re-hashed");
    }

    #[test]
    fn ignore_rules_hidden_files_symlinks_and_size_limit() {
        let t = Tree::new();
        t.put(".gitignore", "build/\n*.log\n");
        t.put("build/out.bin", "x");
        t.put("run.log", "x");
        t.put("src/main.rs", "fn main() {}");
        t.put(".github/ci.yml", "on: push");
        t.put(".git/config", "[core]");
        t.put("big.dat", &"x".repeat(3 * 1024 * 1024));
        std::os::unix::fs::symlink(t.dir().join("src/main.rs"), t.dir().join("link.rs")).unwrap();
        let m = t.snaps.manifest(&t.cap(None)).unwrap();
        assert_eq!(m.files.keys().map(String::as_str).collect::<Vec<_>>(), [".github/ci.yml", ".gitignore", "src/main.rs"]);
    }

    #[test]
    fn a_link_swapped_in_after_the_walk_saw_a_file_is_not_followed() {
        // archive#165: the walk stats `a.txt` (a regular file), then a link to an outside secret takes its place, or a folder
        // above a file becomes a link to an outside folder, before the file is read.
        crate::nofollow::both_modes(|| {
            let t = Tree::new();
            let outside = t.root.join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("a.txt"), "SECRET").unwrap();
            t.put("a.txt", "mine");
            let (file, secret) = (t.dir().join("a.txt"), outside.join("a.txt"));
            crate::nofollow::on_next_use(move || {
                std::fs::remove_file(&file).unwrap();
                std::os::unix::fs::symlink(secret, file).unwrap();
            });
            let m = t.snaps.manifest(&t.cap(None)).unwrap();
            assert!(!m.files.contains_key("a.txt"), "{:?}", m.files);
            assert!(m.skipped.iter().any(|s| s.path == "a.txt" && s.reason == SkipReason::Unreadable), "{:?}", m.skipped);
            assert!(t.snaps.blob(&sha(b"SECRET")).is_err(), "the secret is not stored");

            std::fs::remove_file(t.dir().join("a.txt")).unwrap();
            t.put("sub/a.txt", "mine");
            let (sub, out) = (t.dir().join("sub"), outside.clone());
            crate::nofollow::on_next_use(move || {
                std::fs::rename(&sub, sub.with_file_name("sub.moved")).unwrap();
                std::os::unix::fs::symlink(out, sub).unwrap();
            });
            let m = t.snaps.manifest(&t.cap(None)).unwrap();
            assert!(!m.files.contains_key("sub/a.txt"), "{:?}", m.files);
            assert!(t.snaps.blob(&sha(b"SECRET")).is_err(), "the secret is not stored");
            // Untouched, the same file is captured as usual.
            std::fs::remove_file(t.dir().join("sub")).unwrap();
            std::fs::rename(t.dir().join("sub.moved"), t.dir().join("sub")).unwrap();
            let m = t.snaps.manifest(&t.cap(None)).unwrap();
            assert_eq!(m.files["sub/a.txt"].hash, sha(b"mine"));
        });
    }

    #[test]
    fn too_many_files_is_an_error_not_a_hang() {
        let t = Tree::new();
        for i in 0..5 {
            t.put(&format!("f{i}"), "x");
        }
        let mut s = Snapshots::new(t.root.join("store2"));
        s.max_files = 3;
        assert_eq!(s.capture(&t.dir(), None), Err(SnapError::TooManyFiles(3)));
        assert!(!t.root.join("store2/blobs").exists(), "refused before any file was stored (#23)");
        // Files too large to store count too: a tree of big build outputs is not walked and listed without end.
        let mut s = Snapshots::new(t.root.join("store3"));
        (s.max_files, s.max_file_bytes) = (5, 0);
        assert_eq!(s.manifest(&s.capture(&t.dir(), None).unwrap()).unwrap().skipped.len(), 5);
        t.put("f5", "x");
        assert_eq!(s.capture(&t.dir(), None), Err(SnapError::TooManyFiles(5)));
    }

    #[test]
    fn a_tree_over_the_byte_budget_is_refused_before_anything_is_stored() {
        // #23: a folder of repositories with build trees wrote 1.6 GB of blobs and never finished. The budget is
        // checked on the stat walk, so nothing is read or written.
        let t = Tree::new();
        t.put("a.txt", &"a".repeat(600));
        t.put("b.txt", &"b".repeat(600));
        let mut s = Snapshots::new(t.root.join("store2"));
        s.max_total_bytes = 1000;
        let err = s.capture(&t.dir(), None).unwrap_err();
        assert_eq!(err, SnapError::TooManyBytes(1000));
        assert!(err.to_string().contains("snapshots are skipped"), "{err}");
        assert!(!t.root.join("store2/blobs").exists() && !t.root.join("store2/manifests").exists());
        // Files above the per-file limit are skipped, not counted against the budget.
        s.max_file_bytes = 500;
        let m = s.manifest(&s.capture(&t.dir(), None).unwrap()).unwrap();
        assert!(m.files.is_empty() && m.skipped.len() == 2, "{m:?}");
        s.max_file_bytes = 2 * 1024 * 1024;
        s.max_total_bytes = 1200;
        assert_eq!(s.manifest(&s.capture(&t.dir(), None).unwrap()).unwrap().files.len(), 2, "exactly at the budget is fine");
    }

    #[test]
    fn heavy_build_dirs_and_nested_repo_ignores_are_skipped_outside_a_repository() {
        // #23: a session in a non-git folder above several repositories. Nested `.gitignore` files apply to their own
        // repository, and Cargo `target/` (tagged CACHEDIR.TAG) and `node_modules` are skipped even when nothing ignores them.
        let t = Tree::new();
        t.put("notes.txt", "n");
        t.put("app/.git/HEAD", "ref: refs/heads/main");
        t.put("app/.gitignore", "/dist\n");
        t.put("app/src/main.rs", "fn main() {}");
        t.put("app/dist/bundle.js", "x");
        t.put("lib/src/lib.rs", "");
        t.put("lib/target/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55\n# cargo\n");
        t.put("lib/target/debug/lib.rlib", "x");
        t.put("web/node_modules/pkg/index.js", "x");
        t.put("web/index.js", "x");
        // A directory with a CACHEDIR.TAG that lacks the signature is not a cache directory.
        t.put("docs/CACHEDIR.TAG", "not a tag");
        t.put("docs/target/readme.md", "x");
        let m = t.snaps.manifest(&t.cap(None)).unwrap();
        assert_eq!(
            m.files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["app/.gitignore", "app/src/main.rs", "docs/CACHEDIR.TAG", "docs/target/readme.md", "lib/src/lib.rs", "notes.txt", "web/index.js"]
        );
        // The session directory itself is snapshotted even if it is tagged (the user chose to work there).
        t.put("CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55\n");
        assert!(t.snaps.manifest(&t.cap(None)).unwrap().files.contains_key("notes.txt"));
        // #35: a stray `.gitignore` in a non-git parent directory above the session must not hide `docs/target/readme.md`.
        std::fs::write(t.root.join(".gitignore"), "target/\n").unwrap();
        let m = t.snaps.manifest(&t.cap(None)).unwrap();
        assert!(m.files.contains_key("docs/target/readme.md"), "stray parent .gitignore outside a repo must not apply: {:?}", m.files.keys().collect::<Vec<_>>());
        // Inside an actual git repository, the repo root's `.gitignore` still applies to subdirectories.
        std::fs::create_dir_all(t.root.join(".git")).unwrap();
        let m = t.snaps.manifest(&t.cap(None)).unwrap();
        assert!(!m.files.contains_key("docs/target/readme.md"), "repo root .gitignore should still apply to subdirectories");
    }

    #[test]
    fn a_cancelled_capture_stops_and_writes_no_manifest() {
        let t = Tree::new();
        t.put("a.txt", "x");
        let cancel = AtomicBool::new(true);
        assert_eq!(t.snaps.capture_cancellable(&t.dir(), None, &cancel), Err(SnapError::Cancelled));
        assert!(!t.root.join("store/manifests").exists() && !t.root.join("store/blobs").exists());
        cancel.store(false, Ordering::Relaxed);
        assert!(t.snaps.capture_cancellable(&t.dir(), None, &cancel).is_ok());
    }

    #[test]
    fn diff_reports_added_modified_deleted_with_counts_and_patches() {
        let t = Tree::new();
        t.put("keep.txt", "same\n");
        t.put("mod.txt", "a\nb\nc\n");
        t.put("del.txt", "gone\n");
        t.put("bin.dat", "x");
        std::fs::write(t.dir().join("bin.dat"), [0u8, 1, 2]).unwrap();
        let s1 = t.cap(None);
        t.put("mod.txt", "a\nB\nc\nd\n");
        t.put("new.txt", "fresh\n");
        std::fs::remove_file(t.dir().join("del.txt")).unwrap();
        std::fs::write(t.dir().join("bin.dat"), [0u8, 9]).unwrap();
        let s2 = t.cap(Some(&s1));
        let d = t.snaps.diff(&s1, &s2).unwrap();
        let summary: Vec<_> = d.iter().map(|f| (f.path.as_str(), f.status, f.additions, f.deletions, f.binary)).collect();
        assert_eq!(
            summary,
            [("bin.dat", Status::Modified, 0, 0, true), ("del.txt", Status::Deleted, 0, 1, false), ("mod.txt", Status::Modified, 2, 1, false), ("new.txt", Status::Added, 1, 0, false)]
        );
        let m = d.iter().find(|f| f.path == "mod.txt").unwrap();
        assert!(m.patch.contains("--- a/mod.txt") && m.patch.contains("+++ b/mod.txt") && m.patch.contains("-b\n+B\n") && m.patch.contains("+d"), "{}", m.patch);
        assert!(d.iter().find(|f| f.path == "new.txt").unwrap().patch.contains("--- /dev/null"));
        assert_eq!(t.snaps.diff(&s1, &s1).unwrap(), vec![]);
    }

    #[test]
    fn restore_reverts_edits_recreates_deletes_and_removes_new_files() {
        let t = Tree::new();
        t.put("a.txt", "original");
        t.put("dir/keep.txt", "keep");
        t.put("dir/gone.txt", "will be deleted");
        t.put(".gitignore", "ignored.txt\n");
        t.put("ignored.txt", "never touched");
        let script = t.dir().join("run.sh");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s1 = t.cap(None);

        t.put("a.txt", "edited");
        std::fs::remove_file(t.dir().join("dir/gone.txt")).unwrap();
        t.put("brand/new/file.txt", "new");
        t.put("ignored.txt", "changed but ignored");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();
        let s2 = t.cap(Some(&s1));

        let r = t.snaps.restore(&t.dir(), &s1, Some(&s2)).unwrap();
        assert_eq!(r.before, s2, "the state before the restore is returned (so it can be undone)");
        assert_eq!(r.restored, ["a.txt", "dir/gone.txt", "run.sh"]);
        assert_eq!(r.deleted, ["brand/new/file.txt"]);
        assert_eq!((t.read("a.txt").as_deref(), t.read("dir/gone.txt").as_deref()), (Some("original"), Some("will be deleted")));
        assert!(!t.dir().join("brand").exists(), "directories emptied by the restore are removed");
        assert_eq!(t.read("ignored.txt").as_deref(), Some("changed but ignored"), "ignored files are never touched");
        assert_eq!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755, "mode restored");
        assert_eq!(t.cap(None), s1, "the tree is back to the snapshot exactly");
        // And forward again.
        t.snaps.restore(&t.dir(), &r.before, None).unwrap();
        assert_eq!(t.cap(None), s2);
        assert_eq!(t.read("brand/new/file.txt").as_deref(), Some("new"));
    }

    #[test]
    fn restore_rejects_unsafe_manifests_and_missing_snapshots() {
        let t = Tree::new();
        t.put("a.txt", "x");
        let evil = Manifest { files: BTreeMap::from([("../outside.txt".to_string(), Entry { hash: sha(b"x"), size: 1, mode: 0o644, mtime_ns: 0, ctime_ns: 0 })]), skipped: vec![] };
        write_atomic(&t.snaps.manifest_path("evil"), serde_json::to_string(&evil).unwrap().as_bytes()).unwrap();
        assert!(t.snaps.restore(&t.dir(), "evil", None).unwrap_err().to_string().contains("unsafe path"));
        assert!(matches!(t.snaps.restore(&t.dir(), "nope", None), Err(SnapError::Missing(_))));
        assert!(!t.root.join("outside.txt").exists());
    }

    #[test]
    fn restore_reports_large_files_it_cannot_revert() {
        let mut t = Tree::new();
        t.snaps.max_file_bytes = 100;
        t.put("a.txt", "a");
        t.put("big.json", &"x".repeat(200));
        let s1 = t.cap(None);
        assert_eq!(t.snaps.manifest(&s1).unwrap().skipped.iter().map(|s| (s.path.as_str(), s.reason)).collect::<Vec<_>>(), [("big.json", SkipReason::TooLarge)]);
        std::thread::sleep(Duration::from_millis(20));
        t.put("big.json", &"y".repeat(300)); // modified
        t.put("new-big.json", &"z".repeat(300)); // created
        t.put("a.txt", "edited");
        let s2 = t.cap(Some(&s1));
        let r = t.snaps.restore(&t.dir(), &s1, Some(&s2)).unwrap();
        assert_eq!(r.restored, ["a.txt"]);
        let paths: Vec<_> = r.skipped.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["big.json", "big.json", "new-big.json"], "modified (old and new version) and created");
        assert!(r.skipped.iter().all(|s| s.reason == SkipReason::TooLarge));
        assert!(t.dir().join("new-big.json").exists(), "not deleted: restore cannot know it, but it is reported");
        // An untouched large file is not reported.
        let s3 = t.cap(None);
        assert!(t.snaps.restore(&t.dir(), &s3, None).unwrap().skipped.is_empty());
    }

    #[test]
    fn restore_refuses_symlinked_parent_directories_and_symlink_destinations() {
        let t = Tree::new();
        t.put("src/x.txt", "original");
        t.put("d/y.txt", "y");
        let s1 = t.cap(None);
        let outside = t.root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::remove_dir_all(t.dir().join("src")).unwrap();
        std::os::unix::fs::symlink(&outside, t.dir().join("src")).unwrap();
        let err = t.snaps.restore(&t.dir(), &s1, None).unwrap_err().to_string();
        assert!(err.contains("src") && err.contains("symlink"), "{err}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing written outside the project");
        std::fs::remove_file(t.dir().join("src")).unwrap();
        // A destination that is now a symlink to a directory gets a clear error.
        std::fs::remove_file(t.dir().join("d/y.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, t.dir().join("d/y.txt")).unwrap();
        let err = t.snaps.restore(&t.dir(), &s1, None).unwrap_err().to_string();
        assert!(err.contains("symlink to a directory"), "{err}");
        assert!(t.read("src/x.txt").is_none(), "a refused restore changes nothing");
    }

    #[test]
    fn prune_drops_old_unreferenced_snapshots_and_orphan_blobs() {
        let t = Tree::new();
        t.put("a.txt", "v1");
        let s1 = t.cap(None);
        t.put("a.txt", "v2");
        let s2 = t.cap(Some(&s1));
        assert_eq!(t.snaps.prune(&HashSet::new(), Duration::from_secs(3600)), (0, 0), "nothing is old enough");
        assert_eq!(t.snaps.prune(&HashSet::from([s2.clone()]), Duration::ZERO), (1, 0), "the orphan blob is inside the grace period");
        let mut t = t;
        t.snaps.blob_grace = Duration::ZERO;
        let (m, b) = t.snaps.prune(&HashSet::from([s2.clone()]), Duration::ZERO);
        assert_eq!((m, b), (0, 1), "the blob goes once the grace period is over (s1 went above); s2 is kept");
        assert!(t.snaps.manifest(&s1).is_err() && t.snaps.manifest(&s2).is_ok());
        assert_eq!(t.snaps.restore(&t.dir(), &s2, None).unwrap().restored.len(), 0);
    }

    #[test]
    fn concurrent_captures_of_new_content_do_not_collide() {
        let t = Tree::new();
        for i in 0..40 {
            t.put(&format!("f{i}.txt"), &format!("content {i}"));
        }
        std::thread::scope(|s| {
            let hs: Vec<_> = (0..8).map(|_| s.spawn(|| t.snaps.capture(&t.dir(), None))).collect();
            let ids: Vec<_> = hs.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
            assert!(ids.windows(2).all(|w| w[0] == w[1]));
        });
    }

    #[test]
    fn unchanged_capture_does_not_rewrite_the_manifest() {
        let mut t = Tree::new();
        // Stamps settled well before both captures, so their cache hints match and there is nothing to improve.
        t.snaps.fake_times = Some((T + 60 * NS, T));
        t.put("a.txt", "one");
        let s1 = t.cap(None);
        let mp = t.snaps.manifest_path(&s1);
        std::fs::write(&mp, serde_json::to_string(&t.snaps.manifest(&s1).unwrap()).unwrap() + " ").unwrap(); // marker
        assert_eq!(t.cap(Some(&s1)), s1);
        assert!(std::fs::read_to_string(&mp).unwrap().ends_with(' '), "the existing manifest was left alone");
    }

    #[test]
    fn prune_spares_fresh_blobs_and_snapshots_in_use() {
        // Files are aged by setting their mtime an hour back, and "fresh" means within 10 s: HFS+ rounds mtimes down to the
        // whole second, so sub-second sleeps and limits would make a file touched just now look too old.
        let age = |p: &Path| std::fs::File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        let mut t = Tree::new();
        t.snaps.blob_grace = Duration::from_secs(10);
        t.put("a.txt", "v1");
        let s1 = t.cap(None);
        age(&t.snaps.manifest_path(&s1));
        // A capture in progress re-uses the old blob (its manifest is not written yet): the blob is refreshed.
        let bp = t.snaps.blob_path(&sha(b"v1"));
        age(&bp);
        assert!(touch(&bp));
        t.snaps.prune(&HashSet::new(), Duration::from_secs(10));
        assert!(t.snaps.manifest(&s1).is_err(), "old unreferenced manifest goes");
        assert!(bp.exists(), "a blob touched within the grace period survives");
        // Using a snapshot (restore, diff, capture with prev) marks it as in use.
        t.put("a.txt", "v2");
        let s2 = t.cap(None);
        age(&t.snaps.manifest_path(&s2));
        t.snaps.restore(&t.dir(), &s2, None).unwrap();
        t.snaps.prune(&HashSet::new(), Duration::from_secs(10));
        assert!(t.snaps.manifest(&s2).is_ok(), "a snapshot in use is not pruned by age");
    }

    /// A whole second, as HFS+ stamps files.
    const T: u64 = 1_794_172_009 * NS;

    #[test]
    fn same_second_same_size_edit_is_noticed_with_whole_second_timestamps() {
        // HFS+ (archive#97): every file's mtime and ctime is the same whole second as the capture, so v1 -> v2 keeps the stamp.
        let mut t = Tree::new();
        t.snaps.fake_times = Some((T + NS / 2, T));
        t.put("a.txt", "v1");
        t.put("b.txt", "unchanged");
        let s1 = t.cap(None);
        t.put("a.txt", "v2");
        let s2 = t.cap(Some(&s1));
        assert_ne!(s1, s2, "the edit is captured although size, mtime and ctime are unchanged");
        assert_eq!(t.snaps.diff(&s1, &s2).unwrap().iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        // Undo brings v1 back.
        t.snaps.restore(&t.dir(), &s1, Some(&s2)).unwrap();
        assert_eq!(t.read("a.txt").as_deref(), Some("v1"));
    }

    #[test]
    fn racy_entries_are_re_read_until_they_settle_then_cached() {
        let mut t = Tree::new();
        t.snaps.fake_times = Some((T + NS / 2, T));
        t.put("a.txt", "v1");
        let s1 = t.cap(None);
        assert_eq!(t.snaps.manifest(&s1).unwrap().files["a.txt"].ctime_ns, 0, "changed within the capture's second: not a cache key");
        // 1.5 s later the stamp may still repeat (FAT keeps two seconds), so it is still re-read.
        t.snaps.fake_times = Some((T + 3 * NS / 2, T));
        t.put("a.txt", "v2");
        let s2 = t.cap(Some(&s1));
        assert_ne!(s1, s2);
        // Two seconds on, no later write can get that stamp: the entry settles and the manifest's hints are updated.
        t.snaps.fake_times = Some((T + 2 * NS, T));
        assert_eq!(t.cap(Some(&s2)), s2, "same content, same id");
        assert_eq!(t.snaps.manifest(&s2).unwrap().files["a.txt"].ctime_ns, T, "the settled stamp is stored in place");
        // From now on the stamp is trusted and the file is not read: a change that keeps the stamp (impossible on a
        // real filesystem once settled) shows the cache is used.
        t.put("a.txt", "v3");
        t.snaps.fake_times = Some((T + 5 * NS, T));
        assert_eq!(t.cap(Some(&s2)), s2, "settled entry reused without reading the file");
        // Any change of the stamp is noticed.
        t.snaps.fake_times = Some((T + 5 * NS, T + NS));
        assert_ne!(t.cap(Some(&s2)), s2);
    }

    #[test]
    fn racy_windows_for_whole_second_and_sub_second_timestamps() {
        let st = |m: u64, c: u64| Stamp { size: 1, mtime_ns: m, ctime_ns: c };
        // Whole seconds: two seconds must pass.
        assert!(racy(&st(T, T), T));
        assert!(racy(&st(T, T), T + NS + NS / 2));
        assert!(!racy(&st(T, T), T + 2 * NS));
        // Sub-second timestamps (APFS, ext4) settle after 100 ms, so recently edited files keep their cache too.
        let f = T + 123_456_789;
        assert!(racy(&st(f, f), f + 50_000_000));
        assert!(!racy(&st(f, f), f + 100_000_000));
        // ctime counts: an mtime set back (touch -d, cp -p) does not hide a fresh change.
        assert!(racy(&st(T - 3600 * NS, f), f + 1));
        // Unknown times are never trusted; a capture start before the stamp (clock set back) is racy.
        assert!(racy(&st(0, f), f + NS) && racy(&st(f, 0), f + NS) && racy(&st(f, f), f - NS));
    }

    #[test]
    fn mtime_preserving_change_is_noticed_through_ctime() {
        // Same size, and the mtime put back to what it was (cp -p, tar, rsync -t): ctime still moves. Real timestamps.
        let t = Tree::new();
        let p = t.dir().join("a.txt");
        let old = SystemTime::now() - Duration::from_secs(3600);
        let put_old = |c: &str| {
            t.put("a.txt", c);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        };
        put_old("v1");
        // Wait until the stamp has settled (100 ms, or 2 s with whole-second timestamps) so s1 trusts it.
        while racy(&Stamp::of(&std::fs::metadata(&p).unwrap()), now_ns()) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let s1 = t.cap(None);
        assert_ne!(t.snaps.manifest(&s1).unwrap().files["a.txt"].ctime_ns, 0, "settled");
        put_old("v2");
        assert_ne!(t.cap(Some(&s1)), s1);
    }

    #[test]
    fn old_manifests_without_ctimes_still_load_and_are_re_read() {
        let t = Tree::new();
        t.put("a.txt", "new");
        let m = std::fs::metadata(t.dir().join("a.txt")).unwrap();
        // A manifest written before ctimes were stored, whose size and mtime match but whose hash is stale.
        let mtime_ns = epoch_ns(m.mtime(), m.mtime_nsec());
        let old = format!(r#"{{"files":{{"a.txt":{{"hash":"{}","size":3,"mode":420,"mtime_ns":{mtime_ns}}}}}}}"#, sha(b"old"));
        write_atomic(&t.snaps.manifest_path("old"), old.as_bytes()).unwrap();
        assert_eq!(t.snaps.manifest("old").unwrap().files["a.txt"].ctime_ns, 0);
        let s = t.cap(Some("old"));
        assert_eq!(t.snaps.manifest(&s).unwrap().files["a.txt"].hash, sha(b"new"), "an entry without a ctime is not trusted");
        assert_eq!(s, t.cap(None));
    }
}
