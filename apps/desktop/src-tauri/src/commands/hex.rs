//! Hex (binary) compare IPC surface for the desktop shell.
//!
//! Ownership: wave-1b. Wave-1R wires these handlers into the Tauri
//! invoke handler (`lib.rs`) and owns `commands/mod.rs`.
//!
//! # Paged-fetch rule
//!
//! No command reads a whole file into memory or returns whole-file
//! bytes over IPC. [`hex_compare`] streams both files in 64 KiB chunks
//! and keeps only sizes plus the first-difference offset; the session
//! store keeps paths and summary metadata (never file bytes).
//! [`hex_get_page`] serves bounded windows (`len` clamped to
//! [`MAX_PAGE_LEN`]); [`hex_find`] streams from `from_offset` keeping
//! only a needle-sized overlap buffered.
//!
//! # Engine swap note (Wave-1R / later wave)
//!
//! This module streams bytes directly so it needs no new crate
//! dependency (this wave may not touch `Cargo.toml`). Once
//! `autocompare-compare` is added to the desktop crate, the body of
//! [`summarize_paths`] can delegate to
//! `autocompare_compare::compare_binary_files(left, right, 0)` (or
//! `compare_binary_files_aligned(.., HexAlignment::Complete)` when the
//! UI needs shift-aware offsets) and map `BinaryComparison` onto
//! [`HexSummary`]. DTO shapes stay unchanged, so `ipc/hex.ts` is
//! unaffected.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use autocompare_compare::{
    MAX_VFS_BINARY_STREAM_BYTES, is_read_only_vfs_target, open_vfs_or_local_stream,
};
use autocompare_vfs_api::VfsPluginRegistry;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::AppState;

/// Maximum bytes served per side by one [`hex_get_page`] call.
pub const MAX_PAGE_LEN: u64 = 4096;

/// Streaming chunk size for summary and find scans.
const CHUNK: usize = 64 * 1024;

/// Maximum accepted needle size in bytes for [`hex_find`].
pub const MAX_NEEDLE_BYTES: usize = 256;

/// Summary of one hex comparison. Mirrors `ipc/hex.ts` `HexSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexSummary {
    /// Opaque session id for follow-up `hex_get_page` / `hex_find` calls.
    pub session_id: String,
    /// Size of the left file in bytes.
    pub left_size: u64,
    /// Size of the right file in bytes.
    pub right_size: u64,
    /// True when both files are byte-identical.
    pub equal: bool,
    /// Offset of the first differing byte, if any.
    pub first_diff: Option<u64>,
}

/// One bounded byte window over both files. Mirrors `ipc/hex.ts` `HexPage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexPage {
    /// Session this page belongs to.
    pub session_id: String,
    /// Requested window start.
    pub offset: u64,
    /// Effective window length (requested `len` clamped to [`MAX_PAGE_LEN`]).
    pub len: u64,
    /// Left-file bytes at `[offset, offset + left.len())`; empty past EOF.
    pub left: Vec<u8>,
    /// Right-file bytes at `[offset, offset + right.len())`; empty past EOF.
    pub right: Vec<u8>,
    /// `max(left_size, right_size)`; the UI pages `[0, total)`.
    pub total: u64,
    /// True when bytes remain beyond this window.
    pub truncated: bool,
}

/// Receipt returned after staging a single byte patch. Mirrors `ipc/hex.ts` `HexEditReceipt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexEditReceipt {
    pub session_id: String,
    pub side: String,
    pub offset: u64,
    pub value: u8,
    pub pending_edits: usize,
}

/// Receipt returned after flushing staged edits to disk. Mirrors `ipc/hex.ts` `HexSaveReceipt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexSaveReceipt {
    pub session_id: String,
    pub side: String,
    pub path: String,
    pub bytes_written: u64,
    pub edits_applied: usize,
}

/// Server-side session: paths, sizes, and sparse staged byte edits.
/// File bytes are never cached here; only user-edited offsets live in memory until saved.
#[derive(Debug, Clone)]
struct HexSession {
    left: String,
    right: String,
    left_size: u64,
    right_size: u64,
    left_edits: HashMap<u64, u8>,
    right_edits: HashMap<u64, u8>,
}

static SESSIONS: LazyLock<Mutex<HashMap<String, HexSession>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn new_session_id(prefix: &str) -> String {
    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let nanos: u128 = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos(),
        Err(_) => 0,
    };
    format!("{prefix}-{nanos:x}-{n}-{pid}", pid = std::process::id())
}

fn missing_msg(path: &Path) -> String {
    format!("path not found: {}", path.display())
}

fn io_msg(path: &Path, err: &std::io::Error) -> String {
    format!("reading {} failed: {err}", path.display())
}

fn open_msg(path: &Path, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        missing_msg(path)
    } else {
        io_msg(path, err)
    }
}

fn store_msg() -> String {
    "hex session store unavailable".to_string()
}

fn unknown_session_msg(id: &str) -> String {
    format!("unknown hex session: {id}")
}

fn file_len(path: &Path) -> Result<u64, String> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.len()),
        Err(err) => Err(open_msg(path, &err)),
    }
}

fn get_session(id: &str) -> Result<HexSession, String> {
    match SESSIONS.lock() {
        Ok(guard) => match guard.get(id) {
            Some(session) => Ok(session.clone()),
            None => Err(unknown_session_msg(id)),
        },
        Err(_) => Err(store_msg()),
    }
}

fn put_session(id: &str, session: HexSession) -> Result<(), String> {
    match SESSIONS.lock() {
        Ok(mut guard) => {
            guard.insert(id.to_string(), session);
            Ok(())
        }
        Err(_) => Err(store_msg()),
    }
}

/// Streams both local paths or VFS `#file` URIs and reports `(left_size, right_size, first_diff, equal)`.
fn summarize_uris(
    vfs_reg: &VfsPluginRegistry,
    left: &str,
    right: &str,
) -> Result<(u64, u64, Option<u64>, bool), String> {
    let (left_stream, left_size, _) =
        open_vfs_or_local_stream(vfs_reg, left, MAX_VFS_BINARY_STREAM_BYTES)
            .map_err(|e| e.to_string())?;
    let (right_stream, right_size, _) =
        open_vfs_or_local_stream(vfs_reg, right, MAX_VFS_BINARY_STREAM_BYTES)
            .map_err(|e| e.to_string())?;
    let mut lreader = BufReader::with_capacity(CHUNK, left_stream);
    let mut rreader = BufReader::with_capacity(CHUNK, right_stream);
    let mut base: u64 = 0;
    let mut first_diff: Option<u64> = None;

    loop {
        let (llen, rlen, mismatch) = {
            let lb = match lreader.fill_buf() {
                Ok(buf) => buf,
                Err(err) => return Err(format!("reading {left} failed: {err}")),
            };
            let rb = match rreader.fill_buf() {
                Ok(buf) => buf,
                Err(err) => return Err(format!("reading {right} failed: {err}")),
            };
            let at = lb.iter().zip(rb.iter()).position(|(a, b)| a != b);
            (lb.len(), rb.len(), at)
        };

        if let Some(i) = mismatch {
            let offset = base.saturating_add(i as u64);
            if first_diff.is_none() {
                first_diff = Some(offset);
            }
            break;
        }
        if llen == 0 && rlen == 0 {
            break;
        }
        if llen == 0 || rlen == 0 {
            if first_diff.is_none() {
                first_diff = Some(base);
            }
            break;
        }
        let common = llen.min(rlen);
        lreader.consume(common);
        rreader.consume(common);
        base = base.saturating_add(common as u64);
    }

    let equal = first_diff.is_none();
    Ok((left_size, right_size, first_diff, equal))
}

/// Reads up to `len` bytes at `offset` (clamped to [`MAX_PAGE_LEN`]) over local `Seek` or VFS stream.
fn read_window_uri(
    vfs_reg: &VfsPluginRegistry,
    uri_or_path: &str,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, String> {
    let take = len.min(MAX_PAGE_LEN);
    let count = match usize::try_from(take) {
        Ok(n) => n,
        Err(_) => return Err(format!("page length out of range: {take}")),
    };
    let trimmed = uri_or_path.trim();
    if !vfs_reg.is_virtual_or_scoped_uri(trimmed) {
        let path = Path::new(trimmed);
        let mut cursor = File::open(path).map_err(|err| open_msg(path, &err))?;
        cursor
            .seek(SeekFrom::Start(offset))
            .map_err(|err| io_msg(path, &err))?;
        let mut buf = Vec::new();
        cursor
            .take(count as u64)
            .read_to_end(&mut buf)
            .map_err(|err| io_msg(path, &err))?;
        return Ok(buf);
    }
    let (mut stream, total_len, _) =
        open_vfs_or_local_stream(vfs_reg, trimmed, MAX_VFS_BINARY_STREAM_BYTES)
            .map_err(|e| e.to_string())?;
    if offset >= total_len || count == 0 {
        return Ok(Vec::new());
    }
    if offset > 0 {
        std::io::copy(&mut (&mut stream).take(offset), &mut std::io::sink())
            .map_err(|err| format!("seeking {trimmed} failed: {err}"))?;
    }
    let mut buf = Vec::with_capacity(count);
    stream
        .take(count as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("reading {trimmed} failed: {err}"))?;
    Ok(buf)
}

fn hex_val(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        'a'..='f' => Some(c as u8 - b'a' + 10),
        'A'..='F' => Some(c as u8 - b'A' + 10),
        _ => None,
    }
}

/// Parses user-supplied hex (`"de ad 0A"`; whitespace ignored) into bytes.
fn parse_needle_hex(raw: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<char> = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.is_empty() {
        return Err("empty hex needle".to_string());
    }
    if !digits.len().is_multiple_of(2) {
        return Err("hex needle must have an even number of digits".to_string());
    }
    if digits.len() / 2 > MAX_NEEDLE_BYTES {
        return Err(format!(
            "hex needle too long (max {MAX_NEEDLE_BYTES} bytes)"
        ));
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.chunks(2) {
        let (hi, lo) = match (pair.first(), pair.get(1)) {
            (Some(h), Some(l)) => (*h, *l),
            _ => return Err("hex needle must have an even number of digits".to_string()),
        };
        match (hex_val(hi), hex_val(lo)) {
            (Some(h), Some(l)) => out.push(h * 16 + l),
            _ => return Err(format!("invalid hex digit in needle: {hi}{lo}")),
        }
    }
    Ok(out)
}

/// Streams the file or VFS `#file` URI from `from` and reports the first needle offset.
fn find_in_uri(
    vfs_reg: &VfsPluginRegistry,
    uri_or_path: &str,
    needle: &[u8],
    from: u64,
) -> Result<Option<u64>, String> {
    if needle.is_empty() {
        return Err("empty hex needle".to_string());
    }
    let trimmed = uri_or_path.trim();
    let mut reader: Box<dyn Read + Send> = if !vfs_reg.is_virtual_or_scoped_uri(trimmed) {
        let path = Path::new(trimmed);
        let mut file = File::open(path).map_err(|err| open_msg(path, &err))?;
        file.seek(SeekFrom::Start(from))
            .map_err(|err| io_msg(path, &err))?;
        Box::new(file)
    } else {
        let (mut stream, total_len, _) =
            open_vfs_or_local_stream(vfs_reg, trimmed, MAX_VFS_BINARY_STREAM_BYTES)
                .map_err(|e| e.to_string())?;
        if from >= total_len {
            return Ok(None);
        }
        if from > 0 {
            std::io::copy(&mut (&mut stream).take(from), &mut std::io::sink())
                .map_err(|err| format!("seeking {trimmed} failed: {err}"))?;
        }
        stream
    };

    let keep = needle.len().saturating_sub(1);
    let mut tail: Vec<u8> = Vec::new();
    let mut base = from;
    loop {
        let mut chunk = Vec::new();
        (&mut reader)
            .take(CHUNK as u64)
            .read_to_end(&mut chunk)
            .map_err(|err| format!("reading {trimmed} failed: {err}"))?;
        if chunk.is_empty() {
            return Ok(None);
        }
        let mut haystack = Vec::with_capacity(tail.len() + chunk.len());
        haystack.extend(tail.iter().copied());
        haystack.extend(chunk.iter().copied());
        let window_start = base.saturating_sub(tail.len() as u64);
        if let Some(at) = haystack.windows(needle.len()).position(|w| w == needle) {
            return Ok(Some(window_start.saturating_add(at as u64)));
        }
        let keep_now = keep.min(haystack.len());
        let skip = haystack.len().saturating_sub(keep_now);
        tail = haystack.iter().skip(skip).copied().collect();
        base = base.saturating_add(chunk.len() as u64);
    }
}

fn overlay_edits(buf: &mut [u8], base_offset: u64, edits: &HashMap<u64, u8>) {
    for (&off, &val) in edits {
        if off >= base_offset {
            let rel = off.saturating_sub(base_offset);
            if let Ok(idx) = usize::try_from(rel)
                && let Some(slot) = buf.get_mut(idx)
            {
                *slot = val;
            }
        }
    }
}

/// Core binary/hex comparison backed by an injected [`VfsPluginRegistry`].
pub fn hex_compare_in(
    vfs_reg: &VfsPluginRegistry,
    left: String,
    right: String,
) -> Result<HexSummary, String> {
    let (left_size, right_size, first_diff, equal) =
        summarize_uris(vfs_reg, left.as_str(), right.as_str())?;
    let session_id = new_session_id("hex");
    put_session(
        session_id.as_str(),
        HexSession {
            left,
            right,
            left_size,
            right_size,
            left_edits: HashMap::new(),
            right_edits: HashMap::new(),
        },
    )?;
    Ok(HexSummary {
        session_id,
        left_size,
        right_size,
        equal,
        first_diff,
    })
}

#[tauri::command]
pub fn hex_compare(
    state: State<'_, AppState>,
    left: String,
    right: String,
) -> Result<HexSummary, String> {
    hex_compare_in(state.vfs(), left, right)
}

/// Core paged hex byte window reader backed by an injected [`VfsPluginRegistry`].
pub fn hex_get_page_in(
    vfs_reg: &VfsPluginRegistry,
    session: String,
    offset: u64,
    len: u64,
) -> Result<HexPage, String> {
    let snapshot = get_session(session.as_str())?;
    let take = len.min(MAX_PAGE_LEN);
    let mut left = read_window_uri(vfs_reg, snapshot.left.as_str(), offset, take)?;
    let mut right = read_window_uri(vfs_reg, snapshot.right.as_str(), offset, take)?;
    overlay_edits(left.as_mut_slice(), offset, &snapshot.left_edits);
    overlay_edits(right.as_mut_slice(), offset, &snapshot.right_edits);
    let total = snapshot.left_size.max(snapshot.right_size);
    let got = (left.len() as u64).max(right.len() as u64);
    let truncated = offset.saturating_add(got) < total;
    Ok(HexPage {
        session_id: session,
        offset,
        len: take,
        left,
        right,
        total,
        truncated,
    })
}

/// Serves one bounded byte window over both session files, overlaying any staged edits.
#[tauri::command]
pub fn hex_get_page(
    state: State<'_, AppState>,
    session: String,
    offset: u64,
    len: u64,
) -> Result<HexPage, String> {
    hex_get_page_in(state.vfs(), session, offset, len)
}

/// Stages a single byte patch in memory for `side` (`"left"` or `"right"`).
#[tauri::command]
pub fn hex_apply_edit(
    session: String,
    side: String,
    offset: u64,
    value: u8,
) -> Result<HexEditReceipt, String> {
    let is_left = match side.as_str() {
        "left" => true,
        "right" => false,
        other => return Err(format!("invalid hex side: {other}")),
    };
    let mut guard = SESSIONS.lock().map_err(|_| store_msg())?;
    let entry = guard
        .get_mut(session.as_str())
        .ok_or_else(|| unknown_session_msg(session.as_str()))?;
    let (edits, size) = if is_left {
        (&mut entry.left_edits, entry.left_size)
    } else {
        (&mut entry.right_edits, entry.right_size)
    };
    if offset >= size {
        return Err(format!(
            "offset {offset} is past end of file ({size} bytes)"
        ));
    }
    edits.insert(offset, value);
    let pending_edits = edits.len();
    Ok(HexEditReceipt {
        session_id: session,
        side,
        offset,
        value,
        pending_edits,
    })
}

/// Core implementation of [`hex_save_side`] refusing read-only VFS targets and streaming
/// VFS sources when saving to a new local path.
pub fn hex_save_side_in(
    vfs_reg: &VfsPluginRegistry,
    session: String,
    side: String,
    path: String,
) -> Result<HexSaveReceipt, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_string());
    }
    if is_read_only_vfs_target(vfs_reg, trimmed) {
        return Err(format!(
            "cannot save directly to read-only VFS URI '{trimmed}'"
        ));
    }
    let target = if vfs_reg.is_virtual_or_scoped_uri(trimmed) {
        let parsed = vfs_reg.parse_uri(trimmed).map_err(|e| e.to_string())?;
        if parsed.scheme != "file" {
            return Err(format!(
                "cannot save directly to non-local VFS URI '{trimmed}'"
            ));
        }
        if parsed.subpath.is_root() {
            PathBuf::from(parsed.target)
        } else {
            Path::new(&parsed.target).join(parsed.subpath.as_str())
        }
    } else {
        PathBuf::from(trimmed)
    };

    let is_left = match side.as_str() {
        "left" => true,
        "right" => false,
        other => return Err(format!("invalid hex side: {other}")),
    };
    let (source_uri, edits_vec) = {
        let guard = SESSIONS.lock().map_err(|_| store_msg())?;
        let entry = guard
            .get(session.as_str())
            .ok_or_else(|| unknown_session_msg(session.as_str()))?;
        let src = if is_left { &entry.left } else { &entry.right };
        let map = if is_left {
            &entry.left_edits
        } else {
            &entry.right_edits
        };
        let mut pairs: Vec<(u64, u8)> = map.iter().map(|(&k, &v)| (k, v)).collect();
        pairs.sort_by_key(|(off, _)| *off);
        (src.clone(), pairs)
    };

    if vfs_reg.is_virtual_or_scoped_uri(source_uri.trim()) {
        let (mut stream, _, _) =
            open_vfs_or_local_stream(vfs_reg, &source_uri, MAX_VFS_BINARY_STREAM_BYTES)
                .map_err(|e| e.to_string())?;
        let mut dest = File::create(target.as_path())
            .map_err(|err| format!("creating {} failed: {err}", target.display()))?;
        std::io::copy(&mut stream, &mut dest)
            .map_err(|err| format!("copying stream to {} failed: {err}", target.display()))?;
    } else if target.as_path() != Path::new(source_uri.as_str()) {
        std::fs::copy(Path::new(source_uri.as_str()), target.as_path())
            .map_err(|err| format!("copying to {} failed: {err}", target.display()))?;
    }

    let edits_applied = edits_vec.len();
    if !edits_vec.is_empty() {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(target.as_path())
            .map_err(|err| format!("opening {} for write failed: {err}", target.display()))?;
        for (off, byte) in &edits_vec {
            file.seek(SeekFrom::Start(*off))
                .map_err(|err| format!("seeking {} failed: {err}", target.display()))?;
            file.write_all(&[*byte])
                .map_err(|err| format!("writing {} failed: {err}", target.display()))?;
        }
        file.flush()
            .map_err(|err| format!("flushing {} failed: {err}", target.display()))?;
    }

    let bytes_written = file_len(target.as_path())?;
    if let Ok(mut guard) = SESSIONS.lock()
        && let Some(entry) = guard.get_mut(session.as_str())
    {
        let updated_target = target.display().to_string();
        if is_left {
            entry.left = updated_target;
            entry.left_size = bytes_written;
            entry.left_edits.clear();
        } else {
            entry.right = updated_target;
            entry.right_size = bytes_written;
            entry.right_edits.clear();
        }
    }

    Ok(HexSaveReceipt {
        session_id: session,
        side,
        path,
        bytes_written,
        edits_applied,
    })
}

/// Persists all staged byte edits for `side` to `path` on disk and clears the staged map.
#[tauri::command]
pub fn hex_save_side(
    state: State<'_, AppState>,
    session: String,
    side: String,
    path: String,
) -> Result<HexSaveReceipt, String> {
    hex_save_side_in(state.vfs(), session, side, path)
}

/// Core needle search backed by an injected [`VfsPluginRegistry`].
pub fn hex_find_in(
    vfs_reg: &VfsPluginRegistry,
    session: String,
    needle_hex: String,
    from_offset: u64,
) -> Result<Option<u64>, String> {
    let snapshot = get_session(session.as_str())?;
    let needle = parse_needle_hex(needle_hex.as_str())?;
    find_in_uri(
        vfs_reg,
        snapshot.left.as_str(),
        needle.as_slice(),
        from_offset,
    )
}

/// Finds the first occurrence of `needle_hex` in the session's left
/// file at or after `from_offset`. Returns `Ok(None)` when absent.
#[tauri::command]
pub fn hex_find(
    state: State<'_, AppState>,
    session: String,
    needle_hex: String,
    from_offset: u64,
) -> Result<Option<u64>, String> {
    hex_find_in(state.vfs(), session, needle_hex, from_offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use autocompare_vfs::{
        VfsPath, create_tar_gz_archive, create_zip_archive, default_vfs_plugin_registry,
    };

    fn hex_compare(left: String, right: String) -> Result<HexSummary, String> {
        hex_compare_in(&default_vfs_plugin_registry(), left, right)
    }

    fn hex_get_page(session: String, offset: u64, len: u64) -> Result<HexPage, String> {
        hex_get_page_in(&default_vfs_plugin_registry(), session, offset, len)
    }

    fn hex_save_side(
        session: String,
        side: String,
        path: String,
    ) -> Result<HexSaveReceipt, String> {
        hex_save_side_in(&default_vfs_plugin_registry(), session, side, path)
    }

    fn hex_find(
        session: String,
        needle_hex: String,
        from_offset: u64,
    ) -> Result<Option<u64>, String> {
        hex_find_in(
            &default_vfs_plugin_registry(),
            session,
            needle_hex,
            from_offset,
        )
    }

    #[test]
    fn hex_compare_page_find_and_save_as_over_zip_and_tar_gz_streams() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("hex-vfs-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

        let vp = VfsPath::new("bin/rom.bin").map_err(|e| e.to_string())?;
        let zip_path = dir.join("left.zip");
        let tar_path = dir.join("right.tar.gz");
        std::fs::write(
            &zip_path,
            create_zip_archive(&[(&vp, &[0x10, 0x20, 0xDE, 0xAD, 0x50])])
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(
            &tar_path,
            create_tar_gz_archive(&[(&vp, &[0x10, 0x20, 0xDE, 0xBE, 0x50])])
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

        let left_uri = format!("zip://{}#bin/rom.bin", zip_path.display());
        let right_uri = format!("tar://{}#bin/rom.bin", tar_path.display());
        let vfs = default_vfs_plugin_registry();

        let summary = hex_compare_in(&vfs, left_uri.clone(), right_uri)?;
        assert!(!summary.equal);
        assert_eq!(summary.first_diff, Some(3));

        let page = hex_get_page_in(&vfs, summary.session_id.clone(), 2, 3)?;
        assert_eq!(page.left, vec![0xDE, 0xAD, 0x50]);
        assert_eq!(page.right, vec![0xDE, 0xBE, 0x50]);

        let hit = hex_find_in(&vfs, summary.session_id.clone(), "DEAD".to_string(), 0)?;
        assert_eq!(hit, Some(2));

        // Saving back onto read-only zip:// URI fails cleanly
        assert!(
            hex_save_side_in(
                &vfs,
                summary.session_id.clone(),
                "left".to_string(),
                left_uri
            )
            .is_err()
        );

        // Staging an edit and saving to a new local file streams out of zip:// + patches byte!
        hex_apply_edit(summary.session_id.clone(), "left".to_string(), 3, 0xFF)?;
        let exported = dir.join("patched.bin");
        let receipt = hex_save_side_in(
            &vfs,
            summary.session_id,
            "left".to_string(),
            exported.display().to_string(),
        )?;
        assert_eq!(receipt.edits_applied, 1);
        assert_eq!(
            std::fs::read(&exported).map_err(|e| e.to_string())?,
            vec![0x10, 0x20, 0xDE, 0xFF, 0x50]
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    fn temp_path(tag: &str) -> PathBuf {
        let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "wave1b-hex-{tag}-{pid}-{n}.bin",
            pid = std::process::id()
        ))
    }

    fn write_bytes(path: &Path, bytes: &[u8]) -> bool {
        std::fs::write(path, bytes).is_ok()
    }

    fn remove_quiet(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn identical_files_compare_equal() {
        let left = temp_path("identical-l");
        let right = temp_path("identical-r");
        let bytes = vec![1u8, 2, 3, 250, 0, 77];
        assert!(write_bytes(&left, bytes.as_slice()));
        assert!(write_bytes(&right, bytes.as_slice()));
        let res = hex_compare(left.display().to_string(), right.display().to_string());
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(res.is_ok());
        let summary = match res {
            Ok(s) => s,
            Err(_) => return,
        };
        assert!(summary.equal);
        assert_eq!(summary.first_diff, None);
        assert_eq!(summary.left_size, bytes.len() as u64);
        assert_eq!(summary.right_size, bytes.len() as u64);
        assert!(!summary.session_id.is_empty());
    }

    #[test]
    fn first_diff_offset_reported() {
        let left = temp_path("diff-l");
        let right = temp_path("diff-r");
        assert!(write_bytes(&left, &[1u8, 2, 3, 4]));
        assert!(write_bytes(&right, &[1u8, 2, 9, 4]));
        let res = hex_compare(left.display().to_string(), right.display().to_string());
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(res.is_ok());
        let summary = match res {
            Ok(s) => s,
            Err(_) => return,
        };
        assert!(!summary.equal);
        assert_eq!(summary.first_diff, Some(2));
    }

    #[test]
    fn shorter_prefix_reports_its_len() {
        let left = temp_path("prefix-l");
        let right = temp_path("prefix-r");
        assert!(write_bytes(&left, &[1u8, 2]));
        assert!(write_bytes(&right, &[1u8, 2, 3]));
        let res = hex_compare(left.display().to_string(), right.display().to_string());
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(res.is_ok());
        let summary = match res {
            Ok(s) => s,
            Err(_) => return,
        };
        assert!(!summary.equal);
        assert_eq!(summary.first_diff, Some(2));
    }

    #[test]
    fn empty_files_compare_equal() {
        let left = temp_path("empty-l");
        let right = temp_path("empty-r");
        let empty: Vec<u8> = Vec::new();
        assert!(write_bytes(&left, empty.as_slice()));
        assert!(write_bytes(&right, empty.as_slice()));
        let res = hex_compare(left.display().to_string(), right.display().to_string());
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(res.is_ok());
        let summary = match res {
            Ok(s) => s,
            Err(_) => return,
        };
        assert!(summary.equal);
        assert_eq!(summary.first_diff, None);
        assert_eq!(summary.left_size, 0);
        assert_eq!(summary.right_size, 0);
    }

    #[test]
    fn missing_file_errors() {
        let res = hex_compare(
            "/tmp/wave1b-definitely-missing-left.bin".to_string(),
            "/tmp/wave1b-definitely-missing-right.bin".to_string(),
        );
        assert!(res.is_err());
        let msg = match res {
            Ok(_) => return,
            Err(e) => e,
        };
        assert!(msg.contains("not found"));
    }

    #[test]
    fn page_len_is_clamped() {
        let left = temp_path("page-l");
        let right = temp_path("page-r");
        let bytes: Vec<u8> = (0u32..200).map(|i| (i % 251) as u8).collect();
        assert!(write_bytes(&left, bytes.as_slice()));
        assert!(write_bytes(&right, bytes.as_slice()));
        let cmp = hex_compare(left.display().to_string(), right.display().to_string());
        assert!(cmp.is_ok());
        let session_id = match cmp {
            Ok(s) => s.session_id,
            Err(_) => {
                remove_quiet(&left);
                remove_quiet(&right);
                return;
            }
        };
        let page = hex_get_page(session_id, 0, u64::MAX);
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(page.is_ok());
        let page = match page {
            Ok(p) => p,
            Err(_) => return,
        };
        assert!(page.len <= MAX_PAGE_LEN);
        assert!((page.left.len() as u64) <= MAX_PAGE_LEN);
        assert_eq!(page.left, bytes);
        assert_eq!(page.right, bytes);
        assert!(!page.truncated);
    }

    #[test]
    fn page_past_eof_is_empty() {
        let left = temp_path("eof-l");
        let right = temp_path("eof-r");
        assert!(write_bytes(&left, &[7u8, 8]));
        assert!(write_bytes(&right, &[7u8, 8]));
        let cmp = hex_compare(left.display().to_string(), right.display().to_string());
        assert!(cmp.is_ok());
        let session_id = match cmp {
            Ok(s) => s.session_id,
            Err(_) => {
                remove_quiet(&left);
                remove_quiet(&right);
                return;
            }
        };
        let page = hex_get_page(session_id, 10_000, 64);
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(page.is_ok());
        let page = match page {
            Ok(p) => p,
            Err(_) => return,
        };
        assert!(page.left.is_empty());
        assert!(page.right.is_empty());
        assert!(!page.truncated);
    }

    #[test]
    fn page_unknown_session_errors() {
        let res = hex_get_page("hex-no-such-session".to_string(), 0, 16);
        assert!(res.is_err());
        let msg = match res {
            Ok(_) => return,
            Err(e) => e,
        };
        assert!(msg.contains("unknown hex session"));
    }

    #[test]
    fn find_locates_needle() {
        let left = temp_path("find-l");
        let right = temp_path("find-r");
        assert!(write_bytes(&left, &[10u8, 20, 30, 40, 50]));
        assert!(write_bytes(&right, &[10u8, 20, 30, 40, 50]));
        let cmp = hex_compare(left.display().to_string(), right.display().to_string());
        assert!(cmp.is_ok());
        let session_id = match cmp {
            Ok(s) => s.session_id,
            Err(_) => {
                remove_quiet(&left);
                remove_quiet(&right);
                return;
            }
        };
        let hit = hex_find(session_id.clone(), "1E28".to_string(), 0);
        let miss = hex_find(session_id, "ff".to_string(), 0);
        remove_quiet(&left);
        remove_quiet(&right);
        assert!(hit.is_ok());
        assert!(miss.is_ok());
        assert_eq!(hit.ok(), Some(Some(2)));
        assert_eq!(miss.ok(), Some(None));
    }

    #[test]
    fn find_rejects_bad_hex() {
        for bad in ["", "abc", "zz", "0x1"] {
            let err = parse_needle_hex(bad);
            assert!(err.is_err());
        }
        assert!(parse_needle_hex("de ad 0A").is_ok());
    }

    #[test]
    fn summary_dto_round_trip() {
        let summary = HexSummary {
            session_id: "hex-abc".to_string(),
            left_size: 4,
            right_size: 5,
            equal: false,
            first_diff: Some(2),
        };
        let json_result = serde_json::to_string(&summary);
        assert!(json_result.is_ok());
        let json = match json_result {
            Ok(j) => j,
            Err(_) => return,
        };
        assert!(json.contains("sessionId"));
        assert!(json.contains("firstDiff"));
        let back: Result<HexSummary, _> = serde_json::from_str(json.as_str());
        assert!(back.is_ok());
        assert_eq!(back.ok(), Some(summary));
    }

    #[test]
    fn page_dto_round_trip() {
        let page = HexPage {
            session_id: "hex-abc".to_string(),
            offset: 0,
            len: 2,
            left: vec![1u8, 2],
            right: vec![1u8, 9],
            total: 4,
            truncated: true,
        };
        let json_result = serde_json::to_string(&page);
        assert!(json_result.is_ok());
        let json = match json_result {
            Ok(j) => j,
            Err(_) => return,
        };
        let back: Result<HexPage, _> = serde_json::from_str(json.as_str());
        assert!(back.is_ok());
        assert_eq!(back.ok(), Some(page));
    }

    #[test]
    fn apply_edit_overlays_page_and_saves_to_disk() {
        let left = temp_path("edit-l");
        let right = temp_path("edit-r");
        assert!(write_bytes(&left, &[0x10, 0x20, 0x30, 0x40]));
        assert!(write_bytes(&right, &[0x10, 0x20, 0x30, 0x40]));
        let cmp = hex_compare(left.display().to_string(), right.display().to_string());
        assert!(cmp.is_ok());
        let session_id = match cmp {
            Ok(s) => s.session_id,
            Err(_) => {
                remove_quiet(&left);
                remove_quiet(&right);
                return;
            }
        };
        let edit = hex_apply_edit(session_id.clone(), "right".to_string(), 1, 0xFF);
        assert!(edit.is_ok());
        let page = hex_get_page(session_id.clone(), 0, 16);
        assert!(page.is_ok());
        if let Ok(p) = page {
            assert_eq!(p.right, vec![0x10, 0xFF, 0x30, 0x40]);
        }
        let saved = hex_save_side(session_id, "right".to_string(), right.display().to_string());
        assert!(saved.is_ok());
        if let Ok(receipt) = saved {
            assert_eq!(receipt.edits_applied, 1);
            assert_eq!(receipt.bytes_written, 4);
        }
        let disk = std::fs::read(&right);
        remove_quiet(&left);
        remove_quiet(&right);
        assert_eq!(disk.ok(), Some(vec![0x10, 0xFF, 0x30, 0x40]));
    }
}
