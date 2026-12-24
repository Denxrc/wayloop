//! Thread-safe clipboard history store with optional atomic `0600` disk persistence.

use crate::ClipboardPayload;
use crate::error::{ClipboardError, ClipboardResult};
use image::ImageFormat;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Cursor, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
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
    entries: Vec<HistoryEntry>,
    total_bytes: usize,
    suppressed_hash: Option<(u64, Instant)>,
}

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
        ClipboardPayload::Png(data) => (0x02, data.as_slice()),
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
    payload: ClipboardPayload,
    pinned: bool,
    created_at_unix: u64,
) -> HistoryEntry {
    let hash = content_hash(&payload);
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

fn persist_inner(inner: &HistoryInner) {
    if !inner.config.persist {
        return;
    }
    let Some(path) = inner.persist_path.as_deref() else {
        return;
    };
    if let Err(err) = save_history_file(path, inner.next_id, &inner.entries) {
        warn!(path = ?path, error = %err, "Failed to persist clipboard history to disk");
    }
}

fn save_history_file(path: &Path, next_id: u64, entries: &[HistoryEntry]) -> ClipboardResult<()> {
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

    let count = u32::try_from(entries.len())
        .map_err(|_| ClipboardError::Storage("entry count exceeds u32::MAX".to_string()))?;

    let mut buf = Vec::with_capacity(HISTORY_MAGIC.len() + 8 + 4);
    buf.extend_from_slice(HISTORY_MAGIC);
    buf.extend_from_slice(&next_id.to_be_bytes());
    buf.extend_from_slice(&count.to_be_bytes());

    for entry in entries {
        let (kind_tag, payload_bytes): (u8, &[u8]) = match &entry.payload {
            ClipboardPayload::Text(t) => (1, t.as_bytes()),
            ClipboardPayload::Png(b) => (2, b.as_slice()),
        };
        let len = u32::try_from(payload_bytes.len())
            .map_err(|_| ClipboardError::Storage("entry payload exceeds u32::MAX".to_string()))?;
        buf.extend_from_slice(&entry.id.to_be_bytes());
        buf.push(kind_tag);
        buf.push(u8::from(entry.pinned));
        buf.extend_from_slice(&entry.created_at_unix.to_be_bytes());
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(payload_bytes);
    }

    let counter = HISTORY_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".wayloop_clip_tmp_{}_{}.tmp",
        std::process::id(),
        counter
    ));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp_path)
        .map_err(|err| {
            ClipboardError::Storage(format!("creating temp file {temp_path:?}: {err}"))
        })?;

    if let Err(err) = file.write_all(&buf) {
        let _ = fs::remove_file(&temp_path);
        return Err(ClipboardError::Storage(format!(
            "writing temp file {temp_path:?}: {err}"
        )));
    }
    if let Err(err) = file.sync_all() {
        let _ = fs::remove_file(&temp_path);
        return Err(ClipboardError::Storage(format!(
            "flushing temp file {temp_path:?}: {err}"
        )));
    }
    drop(file);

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
                ClipboardPayload::Png(payload_bytes.to_vec())
            }
            other => {
                return Err(ClipboardError::Storage(format!(
                    "unknown entry kind tag {other} in history file"
                )));
            }
        };

        max_seen_id = max_seen_id.max(id);
        entries.push(build_entry(id, payload, pinned, created_at_unix));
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
}

impl ClipboardHistory {
    /// Creates a new history store, loading from `persist_path` if `config.persist` is enabled.
    pub fn new(config: ClipboardConfig, persist_path: Option<PathBuf>) -> Self {
        let mut inner = HistoryInner {
            config,
            persist_path,
            next_id: 1,
            entries: Vec::new(),
            total_bytes: 0,
            suppressed_hash: None,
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

        Self {
            inner: Mutex::new(inner),
        }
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

    /// Returns the number of entries currently stored in history.
    pub fn len(&self) -> usize {
        self.lock_inner().entries.len()
    }

    /// Returns `true` if clipboard history contains no entries.
    pub fn is_empty(&self) -> bool {
        self.lock_inner().entries.is_empty()
    }

    /// Records a payload in history, deduplicating identical entries and enforcing limits.
    pub fn record(&self, payload: ClipboardPayload) -> Option<u64> {
        let mut inner = self.lock_inner();
        record_inner(&mut inner, payload)
    }

    /// Records a payload observed by the Wayland watcher unless it matches the suppressed loopback hash.
    pub fn record_from_watcher(&self, payload: ClipboardPayload) -> Option<u64> {
        let mut inner = self.lock_inner();
        let incoming_hash = content_hash(&payload);
        if let Some((suppressed, ts)) = inner.suppressed_hash {
            if ts.elapsed() < WATCHER_SUPPRESS_TTL && suppressed == incoming_hash {
                inner.suppressed_hash = None;
                return None;
            }
            if ts.elapsed() >= WATCHER_SUPPRESS_TTL {
                inner.suppressed_hash = None;
            }
        }
        record_inner(&mut inner, payload)
    }

    /// Marks the next watcher notification matching `payload` as a self-originated loopback.
    pub fn suppress_next_watcher_hash(&self, payload: &ClipboardPayload) {
        let hash = content_hash(payload);
        let mut inner = self.lock_inner();
        inner.suppressed_hash = Some((hash, Instant::now()));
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
        let mut inner = self.lock_inner();
        let pos = inner.entries.iter().position(|e| e.id == id)?;
        let mut entry = inner.entries.remove(pos);
        entry.created_at_unix = now_unix_secs();
        let payload = entry.payload.clone();
        inner.entries.insert(0, entry);
        persist_inner(&inner);
        Some(payload)
    }

    /// Deletes entry `id` from history. Returns `true` if an entry was removed.
    pub fn delete(&self, id: u64) -> bool {
        let mut inner = self.lock_inner();
        let Some(pos) = inner.entries.iter().position(|e| e.id == id) else {
            return false;
        };
        let removed = inner.entries.remove(pos);
        inner.total_bytes = inner.total_bytes.saturating_sub(removed.payload.byte_len());
        persist_inner(&inner);
        true
    }

    /// Sets the pinned state of entry `id`. Returns `true` if the entry exists.
    pub fn set_pin(&self, id: u64, pinned: bool) -> bool {
        let mut inner = self.lock_inner();
        let Some(entry) = inner.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        entry.pinned = pinned;
        persist_inner(&inner);
        true
    }

    /// Clears history entries (preserving pinned entries unless `include_pinned` is `true`).
    /// Returns the number of removed entries.
    pub fn clear(&self, include_pinned: bool) -> usize {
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

        if let Some(path) = inner.persist_path.clone()
            && (inner.config.persist || path.exists())
        {
            if inner.entries.is_empty() {
                if let Err(err) = fs::remove_file(&path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    warn!(path = ?path, error = %err, "Failed to remove cleared clipboard history file");
                }
            } else {
                persist_inner(&inner);
            }
        }

        removed
    }

    /// Updates runtime configuration, enforces new limits, and reconciles disk persistence.
    pub fn update_config(&self, new_config: ClipboardConfig) {
        let mut inner = self.lock_inner();
        let was_persist = inner.config.persist;
        inner.config = new_config;

        if inner.config.persist && !was_persist {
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
            } else {
                enforce_limits_inner(&mut inner);
                persist_inner(&inner);
            }
        } else {
            let removed = enforce_limits_inner(&mut inner);
            if inner.config.persist && was_persist && removed {
                persist_inner(&inner);
            }
        }
    }
}

fn record_inner(inner: &mut HistoryInner, payload: ClipboardPayload) -> Option<u64> {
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

    let hash = content_hash(&payload);
    if let Some(pos) = inner
        .entries
        .iter()
        .position(|e| e.hash == hash && e.payload == payload)
    {
        let mut existing = inner.entries.remove(pos);
        existing.created_at_unix = now_unix_secs();
        let id = existing.id;
        inner.entries.insert(0, existing);
        persist_inner(inner);
        return Some(id);
    }

    let id = inner.next_id;
    inner.next_id = inner.next_id.saturating_add(1);
    let entry = build_entry(id, payload, false, now_unix_secs());
    inner.total_bytes = inner.total_bytes.saturating_add(byte_len);
    inner.entries.insert(0, entry);
    enforce_limits_inner(inner);
    persist_inner(inner);
    Some(id)
}

#[cfg(test)]
#[path = "history_test.rs"]
mod tests;
