//! Thread-safe clipboard history store with optional atomic `0600` disk persistence.

use crate::ClipboardPayload;
use crate::error::{ClipboardError, ClipboardResult};
use image::ImageFormat;
use std::collections::VecDeque;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{BufWriter, Cursor, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::warn;
use wayloop_core::{ClipEntryKind, ClipEntryMeta, ClipboardConfig, is_valid_png_header};

/// Binary file header magic and format version for optional persisted history.
const HISTORY_MAGIC: &[u8; 5] = b"WLCH\x01";
/// Upper sanity bound for number of records read from disk.
const MAX_PERSISTED_ENTRIES: usize = 10_000;
/// Maximum Unicode characters retained in a single-line text preview.
const MAX_PREVIEW_CHARS: usize = 160;
/// Duration for suppressing watcher loopback after Wayloop publishes a selection itself.
const WATCHER_SUPPRESS_TTL: Duration = Duration::from_secs(2);
/// Maximum number of concurrent pending self-copy hashes kept in the suppression queue.
const MAX_SUPPRESSED_HASHES: usize = 16;
/// Minimum header length needed to inspect PNG IHDR width and height.
const MIN_PNG_IHDR_LEN: usize = 24;

static HISTORY_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Snapshot returned when listing clipboard history entries over IPC or CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipListSnapshot {
    /// Ordered metadata list (newest first).
    pub entries: Vec<ClipEntryMeta>,
    /// Total bytes occupied by stored payloads.
    pub total_bytes: usize,
    /// Configured total memory budget in bytes.
    pub max_memory_bytes: usize,
    /// Whether disk persistence is currently enabled.
    pub persist: bool,
    /// Whether background clipboard history collection is enabled.
    pub enabled: bool,
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    id: u64,
    hash: u64,
    payload: ClipboardPayload,
    width: Option<u32>,
    height: Option<u32>,
    preview: String,
    created_at_unix: u64,
    pinned: bool,
    /// Cached downscaled PNG thumbnail `(clamped_max_dim, width, height, png_bytes)`.
    cached_preview: Option<(u32, u32, u32, Vec<u8>)>,
}

impl HistoryEntry {
    fn to_meta(&self) -> ClipEntryMeta {
        let kind = match self.payload {
            ClipboardPayload::Text(_) => ClipEntryKind::Text,
            ClipboardPayload::Png(_) => ClipEntryKind::Image,
        };
        ClipEntryMeta {
            id: self.id,
            kind,
            preview: self.preview.clone(),
            byte_len: self.payload.byte_len(),
            width: self.width,
            height: self.height,
            created_at_unix: self.created_at_unix,
            pinned: self.pinned,
        }
    }
}

#[derive(Debug)]
struct HistoryInner {
    config: ClipboardConfig,
    persist_path: Option<PathBuf>,
    next_id: u64,
    mutation_seq: u64,
    entries: Vec<HistoryEntry>,
    total_bytes: usize,
    suppressed_hashes: VecDeque<(u64, Instant)>,
}

/// Cheaply cloned snapshot record streamed to disk via `BufWriter` outside the history mutex.
struct PersistRecord {
    id: u64,
    pinned: bool,
    created_at_unix: u64,
    payload: ClipboardPayload,
}

struct PersistSnapshot {
    path: PathBuf,
    seq: u64,
    next_id: u64,
    records: Vec<PersistRecord>,
}

enum PersistOp {
    Write(PersistSnapshot),
    Remove { path: PathBuf, seq: u64 },
}

const MAX_TEMP_FILE_ATTEMPTS: usize = 64;

/// Parses image width and height from a PNG IHDR chunk without full decoding.
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < MIN_PNG_IHDR_LEN || !is_valid_png_header(bytes) {
        return None;
    }
    if &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Computes a deterministic 64-bit FNV-1a hash prefixed by payload type.
pub fn content_hash(payload: &ClipboardPayload) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let (tag, bytes): (u8, &[u8]) = match payload {
        ClipboardPayload::Text(text) => (0x01, text.as_bytes()),
        ClipboardPayload::Png(data) => (0x02, data.as_ref()),
    };

    let mut hash = FNV_OFFSET ^ u64::from(tag);
    hash = hash.wrapping_mul(FNV_PRIME);
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Collapses whitespace into single spaces and truncates to `160` Unicode scalar values.
pub fn make_text_preview(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;

    for word in text.split_whitespace() {
        let needs_space = !out.is_empty();
        if needs_space {
            if count >= MAX_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count >= MAX_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }

    if truncated {
        out.push('…');
    }
    out
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn build_entry(
    id: u64,
    hash: u64,
    payload: ClipboardPayload,
    pinned: bool,
    created_at_unix: u64,
) -> HistoryEntry {
    let (width, height, preview) = match &payload {
        ClipboardPayload::Text(text) => (None, None, make_text_preview(text)),
        ClipboardPayload::Png(bytes) => match parse_png_dimensions(bytes) {
            Some((w, h)) => (Some(w), Some(h), format!("{w}x{h} PNG")),
            None => (None, None, "PNG".to_string()),
        },
    };
    HistoryEntry {
        id,
        hash,
        payload,
        width,
        height,
        preview,
        created_at_unix,
        pinned,
        cached_preview: None,
    }
}

fn max_allowed_entry_bytes(cfg: &ClipboardConfig) -> usize {
    cfg.effective_max_entry_bytes()
        .min(cfg.effective_max_memory_bytes())
}

fn recompute_total_bytes(entries: &[HistoryEntry]) -> usize {
    entries
        .iter()
        .fold(0usize, |acc, e| acc.saturating_add(e.payload.byte_len()))
}

fn enforce_limits_inner(inner: &mut HistoryInner) -> bool {
    let max_entries = inner.config.effective_max_entries();
    let max_memory = inner.config.effective_max_memory_bytes();
    let mut removed = false;

    while inner.entries.len() > max_entries || inner.total_bytes > max_memory {
        // Prefer evicting the oldest unpinned entry behind index 0 so the newest item survives.
        let evict_idx = inner
            .entries
            .iter()
            .enumerate()
            .skip(1)
            .rev()
            .find(|(_, e)| !e.pinned)
            .map(|(idx, _)| idx)
            .or_else(|| {
                if inner.entries.len() == 1 && !inner.entries[0].pinned {
                    Some(0)
                } else {
                    None
                }
            });

        let Some(idx) = evict_idx else {
            break;
        };
        let evicted = inner.entries.remove(idx);
        inner.total_bytes = inner.total_bytes.saturating_sub(evicted.payload.byte_len());
        removed = true;
    }

    if removed && inner.entries.capacity() > inner.entries.len().saturating_mul(2).max(16) {
        inner.entries.shrink_to_fit();
    }

    removed
}

fn next_mutation_seq(inner: &mut HistoryInner) -> u64 {
    inner.mutation_seq = inner.mutation_seq.saturating_add(1);
    inner.mutation_seq
}

fn take_persist_snapshot(inner: &mut HistoryInner) -> Option<PersistOp> {
    if !inner.config.persist {
        return None;
    }
    let path = inner.persist_path.clone()?;
    let seq = next_mutation_seq(inner);
    let records = inner
        .entries
        .iter()
        .map(|entry| PersistRecord {
            id: entry.id,
            pinned: entry.pinned,
            created_at_unix: entry.created_at_unix,
            payload: entry.payload.clone(),
        })
        .collect();
    Some(PersistOp::Write(PersistSnapshot {
        path,
        seq,
        next_id: inner.next_id,
        records,
    }))
}

fn save_history_file(path: &Path, next_id: u64, records: &[PersistRecord]) -> ClipboardResult<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(parent).map_err(|err| {
            ClipboardError::Storage(format!("creating directory {parent:?}: {err}"))
        })?;
    }

    let count = u32::try_from(records.len())
        .map_err(|_| ClipboardError::Storage("entry count exceeds u32::MAX".to_string()))?;

    let (temp_path, file) = {
        let mut created = None;
        for _ in 0..MAX_TEMP_FILE_ATTEMPTS {
            let counter = HISTORY_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(
                ".wayloop_clip_tmp_{}_{}.tmp",
                std::process::id(),
                counter
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&candidate)
            {
                Ok(f) => {
                    created = Some((candidate, f));
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(ClipboardError::Storage(format!(
                        "creating temp file {candidate:?}: {err}"
                    )));
                }
            }
        }
        created.ok_or_else(|| {
            ClipboardError::Storage(format!(
                "exhausted {MAX_TEMP_FILE_ATTEMPTS} temp file attempts in {parent:?}"
            ))
        })?
    };

    let write_res: ClipboardResult<()> = (|| {
        let mut writer = BufWriter::new(file);
        writer.write_all(HISTORY_MAGIC).map_err(|err| {
            ClipboardError::Storage(format!("writing header to {temp_path:?}: {err}"))
        })?;
        writer.write_all(&next_id.to_be_bytes()).map_err(|err| {
            ClipboardError::Storage(format!("writing next_id to {temp_path:?}: {err}"))
        })?;
        writer.write_all(&count.to_be_bytes()).map_err(|err| {
            ClipboardError::Storage(format!("writing count to {temp_path:?}: {err}"))
        })?;

        for entry in records {
            let (kind_tag, payload_bytes): (u8, &[u8]) = match &entry.payload {
                ClipboardPayload::Text(t) => (1, t.as_bytes()),
                ClipboardPayload::Png(b) => (2, b.as_ref()),
            };
            let len = u32::try_from(payload_bytes.len()).map_err(|_| {
                ClipboardError::Storage("entry payload exceeds u32::MAX".to_string())
            })?;
            writer.write_all(&entry.id.to_be_bytes()).map_err(|err| {
                ClipboardError::Storage(format!("writing entry id to {temp_path:?}: {err}"))
            })?;
            writer
                .write_all(&[kind_tag, u8::from(entry.pinned)])
                .map_err(|err| {
                    ClipboardError::Storage(format!("writing entry flags to {temp_path:?}: {err}"))
                })?;
            writer
                .write_all(&entry.created_at_unix.to_be_bytes())
                .map_err(|err| {
                    ClipboardError::Storage(format!(
                        "writing entry timestamp to {temp_path:?}: {err}"
                    ))
                })?;
            writer.write_all(&len.to_be_bytes()).map_err(|err| {
                ClipboardError::Storage(format!("writing entry len to {temp_path:?}: {err}"))
            })?;
            writer.write_all(payload_bytes).map_err(|err| {
                ClipboardError::Storage(format!("writing entry payload to {temp_path:?}: {err}"))
            })?;
        }

        writer.flush().map_err(|err| {
            ClipboardError::Storage(format!("flushing writer for {temp_path:?}: {err}"))
        })?;
        let file = writer.into_inner().map_err(|err| {
            ClipboardError::Storage(format!("finalizing writer for {temp_path:?}: {err}"))
        })?;
        file.sync_all().map_err(|err| {
            ClipboardError::Storage(format!("flushing temp file {temp_path:?}: {err}"))
        })?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    fs::rename(&temp_path, path).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        ClipboardError::Storage(format!("renaming {temp_path:?} -> {path:?}: {err}"))
    })
}

fn read_exact_slice<'a>(data: &'a [u8], pos: &mut usize, len: usize) -> ClipboardResult<&'a [u8]> {
    let end = pos
        .checked_add(len)
        .ok_or_else(|| ClipboardError::Storage("history file offset overflow".to_string()))?;
    let slice = data
        .get(*pos..end)
        .ok_or_else(|| ClipboardError::Storage("unexpected end of history file".to_string()))?;
    *pos = end;
    Ok(slice)
}

fn read_u64_be(data: &[u8], pos: &mut usize) -> ClipboardResult<u64> {
    let s = read_exact_slice(data, pos, 8)?;
    Ok(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_u32_be(data: &[u8], pos: &mut usize) -> ClipboardResult<u32> {
    let s = read_exact_slice(data, pos, 4)?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn load_history_file(
    path: &Path,
    cfg: &ClipboardConfig,
) -> ClipboardResult<(u64, Vec<HistoryEntry>)> {
    let data = fs::read(path)
        .map_err(|err| ClipboardError::Storage(format!("reading history file {path:?}: {err}")))?;
    let mut pos = 0usize;

    let magic = read_exact_slice(&data, &mut pos, HISTORY_MAGIC.len())?;
    if magic != HISTORY_MAGIC {
        return Err(ClipboardError::Storage(
            "invalid clipboard history magic header".to_string(),
        ));
    }

    let mut next_id = read_u64_be(&data, &mut pos)?;
    let count = read_u32_be(&data, &mut pos)? as usize;
    if count > MAX_PERSISTED_ENTRIES {
        return Err(ClipboardError::Storage(format!(
            "history entry count {count} exceeds maximum {MAX_PERSISTED_ENTRIES}"
        )));
    }

    let max_entry = max_allowed_entry_bytes(cfg);
    let mut entries = Vec::with_capacity(count.min(cfg.effective_max_entries()));
    let mut max_seen_id = 0u64;

    for _ in 0..count {
        let id = read_u64_be(&data, &mut pos)?;
        let flags = read_exact_slice(&data, &mut pos, 2)?;
        let kind_tag = flags[0];
        let pinned = match flags[1] {
            0 => false,
            1 => true,
            other => {
                return Err(ClipboardError::Storage(format!(
                    "invalid pinned flag {other} in history file"
                )));
            }
        };
        let created_at_unix = read_u64_be(&data, &mut pos)?;
        let payload_len = read_u32_be(&data, &mut pos)? as usize;
        if payload_len == 0 || payload_len > max_entry {
            return Err(ClipboardError::Storage(format!(
                "invalid entry payload size {payload_len} (max {max_entry})"
            )));
        }

        let payload_bytes = read_exact_slice(&data, &mut pos, payload_len)?;
        let payload = match kind_tag {
            1 => {
                let text = std::str::from_utf8(payload_bytes).map_err(|err| {
                    ClipboardError::Storage(format!("invalid UTF-8 text entry: {err}"))
                })?;
                ClipboardPayload::Text(text.to_string())
            }
            2 => {
                if !is_valid_png_header(payload_bytes) {
                    return Err(ClipboardError::Storage(
                        "invalid PNG header in persisted history entry".to_string(),
                    ));
                }
                ClipboardPayload::Png(Arc::from(payload_bytes))
            }
            other => {
                return Err(ClipboardError::Storage(format!(
                    "unknown entry kind tag {other} in history file"
                )));
            }
        };

        max_seen_id = max_seen_id.max(id);
        let hash = content_hash(&payload);
        entries.push(build_entry(id, hash, payload, pinned, created_at_unix));
    }

    if pos != data.len() {
        return Err(ClipboardError::Storage(
            "unexpected trailing bytes in clipboard history file".to_string(),
        ));
    }

    next_id = next_id.max(max_seen_id.saturating_add(1)).max(1);
    Ok((next_id, entries))
}

/// Thread-safe clipboard history store backed by RAM with optional `0600` disk persistence.
#[derive(Debug)]
pub struct ClipboardHistory {
    inner: Mutex<HistoryInner>,
    /// Tracks the latest mutation sequence persisted to disk so stale snapshots never overwrite newer state.
    persist_seq: Mutex<u64>,
    entry_count: AtomicUsize,
}

impl ClipboardHistory {
    /// Creates a new history store, loading from `persist_path` if `config.persist` is enabled.
    pub fn new(config: ClipboardConfig, persist_path: Option<PathBuf>) -> Self {
        let mut inner = HistoryInner {
            config,
            persist_path,
            next_id: 1,
            mutation_seq: 0,
            entries: Vec::new(),
            total_bytes: 0,
            suppressed_hashes: VecDeque::new(),
        };

        if inner.config.persist
            && let Some(path) = inner.persist_path.clone()
            && path.exists()
        {
            match load_history_file(&path, &inner.config) {
                Ok((next_id, entries)) => {
                    inner.next_id = next_id;
                    inner.total_bytes = recompute_total_bytes(&entries);
                    inner.entries = entries;
                    enforce_limits_inner(&mut inner);
                }
                Err(err) => {
                    warn!(
                        path = ?path,
                        error = %err,
                        "Failed to load persisted clipboard history; starting empty"
                    );
                }
            }
        }

        let initial_len = inner.entries.len();
        Self {
            inner: Mutex::new(inner),
            persist_seq: Mutex::new(0),
            entry_count: AtomicUsize::new(initial_len),
        }
    }

    fn flush_persist_op(&self, op: Option<PersistOp>) {
        let Some(op) = op else {
            return;
        };
        let mut last_seq = match self.persist_seq.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                warn!("Recovering poisoned clipboard history persist sequence mutex");
                poisoned.into_inner()
            }
        };
        let op_seq = match &op {
            PersistOp::Write(snap) => snap.seq,
            PersistOp::Remove { seq, .. } => *seq,
        };
        if op_seq <= *last_seq {
            return;
        }
        match op {
            PersistOp::Write(snap) => {
                if let Err(err) = save_history_file(&snap.path, snap.next_id, &snap.records) {
                    warn!(path = ?snap.path, error = %err, "Failed to persist clipboard history to disk");
                }
            }
            PersistOp::Remove { path, .. } => {
                if let Err(err) = fs::remove_file(&path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    warn!(path = ?path, error = %err, "Failed to remove cleared clipboard history file");
                }
            }
        }
        *last_seq = op_seq;
    }

    #[cfg(test)]
    fn flush_stale_snapshot_for_test(&self, path: PathBuf, seq: u64, text: &str) {
        self.flush_persist_op(Some(PersistOp::Write(PersistSnapshot {
            path,
            seq,
            next_id: 2,
            records: vec![PersistRecord {
                id: 1,
                pinned: false,
                created_at_unix: now_unix_secs(),
                payload: ClipboardPayload::Text(text.to_string()),
            }],
        })));
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, HistoryInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                warn!("Recovering poisoned clipboard history mutex");
                poisoned.into_inner()
            }
        }
    }

    /// Returns whether background clipboard history collection is enabled.
    pub fn is_enabled(&self) -> bool {
        self.lock_inner().config.enabled
    }

    /// Returns a cloned snapshot of the active clipboard configuration.
    pub fn config_snapshot(&self) -> ClipboardConfig {
        self.lock_inner().config.clone()
    }

    /// Returns the number of entries currently stored in history (lock-free).
    pub fn len(&self) -> usize {
        self.entry_count.load(Ordering::Acquire)
    }

    /// Returns `true` if clipboard history contains no entries (lock-free).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Records a payload in history, deduplicating identical entries and enforcing limits.
    pub fn record(&self, payload: ClipboardPayload) -> Option<u64> {
        let hash = content_hash(&payload);
        self.record_with_hash(payload, hash)
    }

    /// Records a payload using a precomputed `content_hash` to avoid hashing large PNGs twice.
    pub fn record_with_hash(&self, payload: ClipboardPayload, hash: u64) -> Option<u64> {
        let (id, op) = {
            let mut inner = self.lock_inner();
            let id = record_inner_with_hash(&mut inner, payload, hash);
            self.entry_count
                .store(inner.entries.len(), Ordering::Release);
            let op = id.and_then(|_| take_persist_snapshot(&mut inner));
            (id, op)
        };
        self.flush_persist_op(op);
        id
    }

    /// Records a payload observed by the Wayland watcher unless it matches a suppressed loopback hash.
    pub fn record_from_watcher(&self, payload: ClipboardPayload) -> Option<u64> {
        let incoming_hash = content_hash(&payload);
        let (id, op) = {
            let mut inner = self.lock_inner();
            inner
                .suppressed_hashes
                .retain(|&(_, ts)| ts.elapsed() < WATCHER_SUPPRESS_TTL);
            if let Some(pos) = inner
                .suppressed_hashes
                .iter()
                .position(|&(h, _)| h == incoming_hash)
            {
                inner.suppressed_hashes.remove(pos);
                return None;
            }
            let id = record_inner_with_hash(&mut inner, payload, incoming_hash);
            self.entry_count
                .store(inner.entries.len(), Ordering::Release);
            let op = id.and_then(|_| take_persist_snapshot(&mut inner));
            (id, op)
        };
        self.flush_persist_op(op);
        id
    }

    /// Enqueues a precomputed content hash so the matching watcher notification is ignored once.
    pub fn suppress_hash(&self, hash: u64) {
        let mut inner = self.lock_inner();
        inner
            .suppressed_hashes
            .retain(|&(_, ts)| ts.elapsed() < WATCHER_SUPPRESS_TTL);
        while inner.suppressed_hashes.len() >= MAX_SUPPRESSED_HASHES {
            inner.suppressed_hashes.pop_front();
        }
        inner.suppressed_hashes.push_back((hash, Instant::now()));
    }

    /// Removes one pending suppression entry for `hash` (called if `backend.copy()` fails).
    pub fn remove_suppressed_hash(&self, hash: u64) {
        let mut inner = self.lock_inner();
        if let Some(pos) = inner
            .suppressed_hashes
            .iter()
            .rposition(|&(h, _)| h == hash)
        {
            inner.suppressed_hashes.remove(pos);
        }
    }

    /// Marks the next watcher notification matching `payload` as a self-originated loopback.
    pub fn suppress_next_watcher_hash(&self, payload: &ClipboardPayload) {
        self.suppress_hash(content_hash(payload));
    }

    /// Returns lightweight metadata for up to `limit` entries (newest first).
    pub fn list(&self, limit: Option<usize>) -> ClipListSnapshot {
        let inner = self.lock_inner();
        let count = limit.unwrap_or(inner.entries.len());
        let entries = inner
            .entries
            .iter()
            .take(count)
            .map(HistoryEntry::to_meta)
            .collect();
        ClipListSnapshot {
            entries,
            total_bytes: inner.total_bytes,
            max_memory_bytes: inner.config.effective_max_memory_bytes(),
            persist: inner.config.persist,
            enabled: inner.config.enabled,
        }
    }

    /// Returns a cloned payload for `id`, if present.
    pub fn get_payload(&self, id: u64) -> Option<ClipboardPayload> {
        let inner = self.lock_inner();
        inner
            .entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.payload.clone())
    }

    /// Generates a downscaled PNG thumbnail for an image history entry without holding the mutex.
    pub fn get_preview_png(&self, id: u64, max_dim: u32) -> ClipboardResult<(u32, u32, Vec<u8>)> {
        let clamped = max_dim.clamp(16, 512);
        let png_bytes = {
            let inner = self.lock_inner();
            let entry = inner
                .entries
                .iter()
                .find(|e| e.id == id)
                .ok_or(ClipboardError::EntryNotFound(id))?;
            if let Some((cached_dim, w, h, bytes)) = entry.cached_preview.as_ref()
                && *cached_dim == clamped
            {
                return Ok((*w, *h, bytes.clone()));
            }
            match &entry.payload {
                ClipboardPayload::Png(bytes) => bytes.clone(),
                ClipboardPayload::Text(_) => {
                    return Err(ClipboardError::ServeFailed(format!(
                        "clipboard entry {id} is text, not an image"
                    )));
                }
            }
        };

        let img = image::load_from_memory_with_format(&png_bytes, ImageFormat::Png)
            .map_err(|err| ClipboardError::ServeFailed(format!("decoding PNG preview: {err}")))?;
        let thumb = img.thumbnail(clamped, clamped);
        let width = thumb.width();
        let height = thumb.height();

        let mut out = Cursor::new(Vec::new());
        thumb
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|err| ClipboardError::ServeFailed(format!("encoding PNG preview: {err}")))?;
        let mut out_bytes = out.into_inner();
        out_bytes.shrink_to_fit();

        let mut inner = self.lock_inner();
        if let Some(entry) = inner.entries.iter_mut().find(|e| e.id == id) {
            entry.cached_preview = Some((clamped, width, height, out_bytes.clone()));
        }

        Ok((width, height, out_bytes))
    }

    /// Moves entry `id` to the front of history, refreshes its timestamp, and returns its payload.
    pub fn promote(&self, id: u64) -> Option<ClipboardPayload> {
        let (payload, op) = {
            let mut inner = self.lock_inner();
            let pos = inner.entries.iter().position(|e| e.id == id)?;
            let mut entry = inner.entries.remove(pos);
            entry.created_at_unix = now_unix_secs();
            let payload = entry.payload.clone();
            inner.entries.insert(0, entry);
            (payload, take_persist_snapshot(&mut inner))
        };
        self.flush_persist_op(op);
        Some(payload)
    }

    /// Deletes entry `id` from history. Returns `true` if an entry was removed.
    pub fn delete(&self, id: u64) -> bool {
        let op = {
            let mut inner = self.lock_inner();
            let Some(pos) = inner.entries.iter().position(|e| e.id == id) else {
                return false;
            };
            let removed = inner.entries.remove(pos);
            inner.total_bytes = inner.total_bytes.saturating_sub(removed.payload.byte_len());
            self.entry_count
                .store(inner.entries.len(), Ordering::Release);
            take_persist_snapshot(&mut inner)
        };
        self.flush_persist_op(op);
        true
    }

    /// Sets the pinned state of entry `id`. Returns `true` if the entry exists.
    pub fn set_pin(&self, id: u64, pinned: bool) -> bool {
        let op = {
            let mut inner = self.lock_inner();
            let Some(entry) = inner.entries.iter_mut().find(|e| e.id == id) else {
                return false;
            };
            entry.pinned = pinned;
            take_persist_snapshot(&mut inner)
        };
        self.flush_persist_op(op);
        true
    }

    /// Clears history entries (preserving pinned entries unless `include_pinned` is `true`).
    /// Returns the number of removed entries.
    pub fn clear(&self, include_pinned: bool) -> usize {
        let (removed, op) = {
            let mut inner = self.lock_inner();
            let before = inner.entries.len();
            if include_pinned {
                inner.entries.clear();
            } else {
                inner.entries.retain(|e| e.pinned);
            }
            inner.entries.shrink_to_fit();
            inner.total_bytes = recompute_total_bytes(&inner.entries);
            let removed = before.saturating_sub(inner.entries.len());
            self.entry_count
                .store(inner.entries.len(), Ordering::Release);

            let op = if let Some(path) = inner.persist_path.clone()
                && (inner.config.persist || path.exists())
            {
                if inner.entries.is_empty() {
                    let seq = next_mutation_seq(&mut inner);
                    Some(PersistOp::Remove { path, seq })
                } else {
                    take_persist_snapshot(&mut inner)
                }
            } else {
                None
            };
            (removed, op)
        };

        self.flush_persist_op(op);
        removed
    }

    /// Updates runtime configuration, enforces new limits, and reconciles disk persistence.
    pub fn update_config(&self, new_config: ClipboardConfig) {
        let op = {
            let mut inner = self.lock_inner();
            let was_persist = inner.config.persist;
            inner.config = new_config;

            let op = if inner.config.persist && !was_persist {
                if inner.entries.is_empty()
                    && let Some(path) = inner.persist_path.clone()
                    && path.exists()
                {
                    match load_history_file(&path, &inner.config) {
                        Ok((next_id, entries)) => {
                            inner.next_id = next_id;
                            inner.total_bytes = recompute_total_bytes(&entries);
                            inner.entries = entries;
                            enforce_limits_inner(&mut inner);
                        }
                        Err(err) => {
                            warn!(
                                path = ?path,
                                error = %err,
                                "Failed to load persisted clipboard history during config reload"
                            );
                        }
                    }
                    None
                } else {
                    enforce_limits_inner(&mut inner);
                    take_persist_snapshot(&mut inner)
                }
            } else {
                let removed = enforce_limits_inner(&mut inner);
                if inner.config.persist && was_persist && removed {
                    take_persist_snapshot(&mut inner)
                } else {
                    None
                }
            };
            self.entry_count
                .store(inner.entries.len(), Ordering::Release);
            op
        };
        self.flush_persist_op(op);
    }
}

fn record_inner_with_hash(
    inner: &mut HistoryInner,
    payload: ClipboardPayload,
    hash: u64,
) -> Option<u64> {
    if !inner.config.enabled || payload.is_empty() {
        return None;
    }

    let byte_len = payload.byte_len();
    if byte_len > max_allowed_entry_bytes(&inner.config) {
        return None;
    }

    if let ClipboardPayload::Png(bytes) = &payload
        && !is_valid_png_header(bytes)
    {
        return None;
    }

    if let Some(pos) = inner
        .entries
        .iter()
        .position(|e| e.hash == hash && e.payload == payload)
    {
        let mut existing = inner.entries.remove(pos);
        existing.created_at_unix = now_unix_secs();
        let id = existing.id;
        inner.entries.insert(0, existing);
        return Some(id);
    }

    let id = inner.next_id;
    inner.next_id = inner.next_id.saturating_add(1);
    let entry = build_entry(id, hash, payload, false, now_unix_secs());
    inner.total_bytes = inner.total_bytes.saturating_add(byte_len);
    inner.entries.insert(0, entry);
    enforce_limits_inner(inner);
    Some(id)
}

#[cfg(test)]
#[path = "history_test.rs"]
mod tests;
