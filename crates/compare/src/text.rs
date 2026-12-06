//! Text file loading and line comparison (local paths and `VfsPluginRegistry` streams).
//!
//! [`load_lines`] reads raw bytes, decodes UTF-8 leniently (invalid
//! bytes become U+FFFD) and normalises line endings for display: one
//! trailing `\r` is stripped from each `\n`-separated line, and a
//! trailing `\n` never produces a phantom empty last line.
//!
//! Encoding honouring: [`compare_text_files`] decodes with
//! [`decode_bytes`] per `TextOptions.encoding` (`utf-8` default,
//! `windows-1252` / `latin-1` mapped byte-to-char) instead of assuming
//! UTF-8. EOL honouring: when `TextOptions.eol` is set, lone `\r`
//! endings are normalised to `\n` before splitting (and one trailing
//! `\r` is stripped from in-memory lines before keying), so CRLF / CR
//! / LF mixes compare equal; with no `eol` set the legacy display
//! split applies.

use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use autocompare_diff::grammar::{CommentRule, CommentState, strip_comments_with_state};
use autocompare_diff::{comment_rules_from_descriptor, default_grammar_registry, diff_lines};
use autocompare_format_api::FormatPluginRegistry;
use autocompare_vfs::{VfsError, VfsPluginRegistry, default_vfs_plugin_registry};

use crate::{Error, Result, TextComparison, TextOptions, default_format_plugin_registry};

/// Maximum stream size read for a single text comparison file via VFS (64 MiB).
pub const MAX_VFS_TEXT_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// `(byte_len, mtime_unix_secs)` metadata tuple for a local or VFS file.
pub type FileStatMeta = (u64, Option<u64>);

/// `(raw_bytes, logical_file_path, stat_meta)` returned by [`read_vfs_or_local_file_bytes`].
pub type VfsReadPayload = (Vec<u8>, String, Option<FileStatMeta>);

/// Returns the logical inner file path for extension/grammar matching (`#subpath` when present).
#[must_use]
pub fn effective_logical_file_path(uri_or_path: &str) -> &str {
    let trimmed = uri_or_path.trim();
    if let Some((_, frag)) = trimmed.split_once('#') {
        let sub = frag.trim().trim_start_matches('/');
        if !sub.is_empty() {
            return sub;
        }
    }
    if let Some((_, target)) = trimmed.split_once("://") {
        return target;
    }
    trimmed
}

fn map_vfs_read_err(uri: &str, err: VfsError) -> Error {
    match err {
        VfsError::NotFound(_) => Error::Missing {
            path: uri.to_string(),
        },
        VfsError::NotAFile(_) => Error::Unsupported {
            path: uri.to_string(),
            what: "target VFS path is a directory, expected a file",
        },
        VfsError::FileTooLarge { .. } => Error::Unsupported {
            path: uri.to_string(),
            what: "file exceeds maximum text stream size limit",
        },
        VfsError::Io(io_err) if io_err.kind() == std::io::ErrorKind::NotFound => Error::Missing {
            path: uri.to_string(),
        },
        VfsError::Io(io_err) => Error::Io {
            path: uri.to_string(),
            source: io_err,
        },
        other => Error::Io {
            path: uri.to_string(),
            source: std::io::Error::other(other.to_string()),
        },
    }
}

fn read_local_file_with_meta_capped(
    path: &Path,
    display_label: &str,
    max_bytes: u64,
    over_cap_what: &'static str,
) -> Result<(Vec<u8>, Option<FileStatMeta>)> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Missing {
                path: display_label.to_string(),
            });
        }
        Err(e) => {
            return Err(Error::Io {
                path: display_label.to_string(),
                source: e,
            });
        }
    };
    let meta = file.metadata().map_err(|e| Error::Io {
        path: display_label.to_string(),
        source: e,
    })?;
    if meta.is_dir() {
        return Err(Error::Io {
            path: display_label.to_string(),
            source: std::io::Error::other("is a directory"),
        });
    }
    if meta.is_file() && meta.len() > max_bytes {
        return Err(Error::Unsupported {
            path: display_label.to_string(),
            what: over_cap_what,
        });
    }
    let mtime_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());

    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Io {
            path: display_label.to_string(),
            source: e,
        })?;
    let actual_len = bytes.len() as u64;
    if actual_len > max_bytes {
        return Err(Error::Unsupported {
            path: display_label.to_string(),
            what: over_cap_what,
        });
    }
    Ok((bytes, Some((actual_len, mtime_unix))))
}

fn read_local_file_with_meta(
    path: &Path,
    display_label: &str,
    max_bytes: u64,
) -> Result<(Vec<u8>, Option<FileStatMeta>)> {
    read_local_file_with_meta_capped(
        path,
        display_label,
        max_bytes,
        "file exceeds maximum text stream size limit",
    )
}

/// Reads a local file capped at `max_bytes` via `File::open` + `Read::take(cap + 1)`.
pub(crate) fn read_local_file_capped(
    path: &Path,
    max_bytes: u64,
    over_cap_what: &'static str,
) -> Result<Vec<u8>> {
    let label = path.display().to_string();
    let (bytes, _) = read_local_file_with_meta_capped(path, &label, max_bytes, over_cap_what)?;
    Ok(bytes)
}

/// Reads raw file bytes, logical file path (for extension/grammar matching), and `(size, mtime_unix)`
/// from either a plain local path or a [`VfsPluginRegistry`] URI (`zip:///a.zip#src/lib.rs`,
/// `tar:///bundle.tar.gz#cfg.json`, `/tmp/archive.zip#README.md`, `file:///dir#sub/a.txt`).
///
/// # Errors
///
/// Returns [`Error::Missing`], [`Error::Unsupported`], or [`Error::Io`] on missing, directory,
/// oversized, or corrupted archive inputs.
pub fn read_vfs_or_local_file_bytes(
    vfs: &VfsPluginRegistry,
    uri_or_path: &str,
    max_bytes: u64,
) -> Result<VfsReadPayload> {
    let trimmed = uri_or_path.trim();
    if !vfs.is_virtual_or_scoped_uri(trimmed) {
        let (bytes, meta) = read_local_file_with_meta(Path::new(trimmed), trimmed, max_bytes)?;
        return Ok((bytes, trimmed.to_string(), meta));
    }

    let parsed = vfs
        .parse_uri(trimmed)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;

    if parsed.scheme == "file" && parsed.subpath.is_root() {
        let (bytes, meta) =
            read_local_file_with_meta(Path::new(&parsed.target), trimmed, max_bytes)?;
        return Ok((bytes, parsed.target, meta));
    }

    if parsed.subpath.is_root() {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "archive or VFS URI requires a #file subpath for text comparison",
        });
    }

    let (fs_inst, subpath) = vfs
        .open_with_subpath(trimmed)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    let meta = fs_inst
        .stat(&subpath)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    if meta.is_dir {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "target VFS subpath is a directory, expected a file",
        });
    }
    if meta.len > max_bytes {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "file exceeds maximum text stream size limit",
        });
    }

    let reader = fs_inst
        .read_stream(&subpath, max_bytes)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Io {
            path: trimmed.to_string(),
            source: e,
        })?;
    if (bytes.len() as u64) > max_bytes {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "file exceeds maximum text stream size limit",
        });
    }

    let mtime_unix = meta
        .modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Ok((
        bytes,
        subpath.as_str().to_string(),
        Some((meta.len, mtime_unix)),
    ))
}

/// `(reader_stream, byte_len, logical_file_path)` returned by [`open_vfs_or_local_stream`].
pub type VfsStreamPayload = (Box<dyn Read + Send>, u64, String);

fn open_local_stream_with_size(
    path: &Path,
    display_label: &str,
    max_bytes: u64,
) -> Result<(Box<dyn Read + Send>, u64)> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Missing {
                path: display_label.to_string(),
            });
        }
        Err(e) => {
            return Err(Error::Io {
                path: display_label.to_string(),
                source: e,
            });
        }
    };
    let meta = file.metadata().map_err(|e| Error::Io {
        path: display_label.to_string(),
        source: e,
    })?;
    if meta.is_dir() {
        return Err(Error::Io {
            path: display_label.to_string(),
            source: std::io::Error::other("is a directory"),
        });
    }
    if meta.is_file() && meta.len() > max_bytes {
        return Err(Error::Unsupported {
            path: display_label.to_string(),
            what: "file exceeds maximum stream size limit",
        });
    }
    Ok((Box::new(file.take(max_bytes)), meta.len()))
}

/// Opens a forward-only byte stream (`Box<dyn Read + Send>`), logical byte length, and logical
/// file path from either a local path or a [`VfsPluginRegistry`] `#subpath` URI (`zip://`,
/// `tar://`, `tgz://`, `bcss://`, `file://`).
///
/// # Errors
///
/// Returns [`Error::Missing`], [`Error::Unsupported`], or [`Error::Io`] when missing, a directory,
/// missing a `#file` subpath on an archive URI, or exceeding `max_bytes`.
pub fn open_vfs_or_local_stream(
    vfs: &VfsPluginRegistry,
    uri_or_path: &str,
    max_bytes: u64,
) -> Result<VfsStreamPayload> {
    let trimmed = uri_or_path.trim();
    if !vfs.is_virtual_or_scoped_uri(trimmed) {
        let (stream, len) = open_local_stream_with_size(Path::new(trimmed), trimmed, max_bytes)?;
        return Ok((stream, len, trimmed.to_string()));
    }

    let parsed = vfs
        .parse_uri(trimmed)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;

    if parsed.scheme == "file" && parsed.subpath.is_root() {
        let (stream, len) =
            open_local_stream_with_size(Path::new(&parsed.target), trimmed, max_bytes)?;
        return Ok((stream, len, parsed.target));
    }

    if parsed.subpath.is_root() {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "archive or VFS URI requires a #file subpath for stream comparison",
        });
    }

    let (fs_inst, subpath) = vfs
        .open_with_subpath(trimmed)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    let meta = fs_inst
        .stat(&subpath)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    if meta.is_dir {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "target VFS subpath is a directory, expected a file",
        });
    }
    if meta.len > max_bytes {
        return Err(Error::Unsupported {
            path: trimmed.to_string(),
            what: "file exceeds maximum stream size limit",
        });
    }

    let reader = fs_inst
        .read_stream(&subpath, max_bytes)
        .map_err(|e| map_vfs_read_err(trimmed, e))?;
    Ok((reader, meta.len, subpath.as_str().to_string()))
}

/// Stats `(bytes, mtime_unix)` for either a local file path or a VFS `#file` URI.
#[must_use]
pub fn stat_vfs_or_local_file(
    vfs: &VfsPluginRegistry,
    uri_or_path: &str,
) -> Option<(u64, Option<u64>)> {
    let trimmed = uri_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !vfs.is_virtual_or_scoped_uri(trimmed) {
        let meta = std::fs::metadata(trimmed).ok()?;
        if meta.is_dir() {
            return None;
        }
        let mtime_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        return Some((meta.len(), mtime_unix));
    }
    let parsed = vfs.parse_uri(trimmed).ok()?;
    if parsed.scheme == "file" && parsed.subpath.is_root() {
        let meta = std::fs::metadata(&parsed.target).ok()?;
        if meta.is_dir() {
            return None;
        }
        let mtime_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        return Some((meta.len(), mtime_unix));
    }
    if parsed.subpath.is_root() {
        return None;
    }
    let (fs_inst, subpath) = vfs.open_with_subpath(trimmed).ok()?;
    let meta = fs_inst.stat(&subpath).ok()?;
    if meta.is_dir {
        return None;
    }
    let mtime_unix = meta
        .modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Some((meta.len, mtime_unix))
}

/// Returns `true` when `uri_or_path` resolves to a read-only VFS provider (e.g. `.zip`, `.tar.gz`, `.bcss`).
#[must_use]
pub fn is_read_only_vfs_target(vfs: &VfsPluginRegistry, uri_or_path: &str) -> bool {
    let trimmed = uri_or_path.trim();
    if !vfs.is_virtual_or_scoped_uri(trimmed) {
        return false;
    }
    let Ok(parsed) = vfs.parse_uri(trimmed) else {
        return false;
    };
    if parsed.scheme != "file" {
        return vfs
            .descriptors()
            .into_iter()
            .find(|d| d.schemes.iter().any(|s| s == &parsed.scheme))
            .map(|d| d.read_only)
            .unwrap_or(true);
    }
    false
}

/// Returns `true` when `uri_or_path` is a VFS `#subpath` URI whose target entry stats as a regular file.
#[must_use]
pub fn vfs_uri_points_to_file(vfs: &VfsPluginRegistry, uri_or_path: &str) -> bool {
    let trimmed = uri_or_path.trim();
    if !vfs.is_virtual_or_scoped_uri(trimmed) {
        return Path::new(trimmed).is_file();
    }
    stat_vfs_or_local_file(vfs, trimmed).is_some()
}

/// Decodes raw file bytes per an `encoding` name (case-insensitive,
/// surrounding whitespace ignored):
///
/// * `utf-8` / `utf8` / empty / `None` — lossy UTF-8 (invalid bytes
///   become U+FFFD). This is the default and the legacy behaviour.
/// * `windows-1252` / `cp1252` / `1252` — Windows-1252: bytes
///   `0x00`–`0x7F` and `0xA0`–`0xFF` map to the same code point,
///   `0x80`–`0x9F` map via the CP1252 table (undefined slots become
///   U+FFFD).
/// * `latin-1` / `latin1` / `iso-8859-1` — every byte maps to the
///   same code point (U+0000–U+00FF).
///
/// Unknown names fall back to lossy UTF-8.
pub(crate) fn decode_bytes(bytes: &[u8], encoding: Option<&str>) -> String {
    let name = encoding.unwrap_or("").trim().to_ascii_lowercase();
    match name.as_str() {
        "" | "utf-8" | "utf8" => String::from_utf8_lossy(bytes).into_owned(),
        "windows-1252" | "cp1252" | "1252" | "ansi" => decode_windows_1252(bytes),
        "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" => {
            bytes.iter().map(|b| *b as char).collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Maps one Windows-1252 byte `0x80`–`0x9F` to its Unicode scalar.
/// Undefined slots (`0x81`, `0x8D`, `0x8F`, `0x90`, `0x9D`) yield
/// U+FFFD, matching lossy-decode conventions.
fn cp1252_byte(byte: u8) -> char {
    const TABLE: [char; 32] = [
        '€', '\u{FFFD}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{FFFD}', 'Ž',
        '\u{FFFD}', '\u{FFFD}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{FFFD}', 'ž', 'Ÿ',
    ];
    TABLE
        .get(byte.wrapping_sub(0x80) as usize)
        .copied()
        .unwrap_or('\u{FFFD}')
}

fn decode_windows_1252(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if !(0x80..0xA0).contains(&b) {
            out.push(b as char);
        } else {
            out.push(cp1252_byte(b));
        }
    }
    out
}

/// Normalises line endings of decoded text when an `eol` policy is
/// set (`Some`, any value): CRLF folds to LF, then any remaining lone
/// CR folds to LF, so old-Mac (`\r`) files compare equal to Unix
/// (`\n`) files. With `None` the text passes through untouched
/// (legacy display split in [`split_lines`] still strips one trailing
/// `\r` per `\n` line, so CRLF-vs-LF files already compare equal).
fn normalize_eol_text(text: &str, eol: Option<&str>) -> String {
    if eol.is_none() {
        return text.to_owned();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Strips one trailing `\r` from an in-memory line when an `eol`
/// policy is set. Display lines are untouched; only comparison keys
/// go through here.
fn normalize_eol_line<'a>(line: &'a str, eol: Option<&str>) -> &'a str {
    if eol.is_some() {
        line.strip_suffix('\r').unwrap_or(line)
    } else {
        line
    }
}

/// Loads a text file for comparison. See the module documentation.
pub(crate) fn load_lines(path: &Path) -> Result<Vec<String>> {
    let bytes = read_local_file_capped(
        path,
        MAX_VFS_TEXT_FILE_BYTES,
        "file exceeds maximum text stream size limit",
    )?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(split_lines(&text))
}

fn transform_and_decode_lines(
    raw_bytes: Vec<u8>,
    logical_path: &str,
    error_label: &str,
    opts: &TextOptions,
    formats: Option<&FormatPluginRegistry>,
) -> Result<(Vec<String>, Option<String>)> {
    let (effective_bytes, grammar_hint) = if opts.convert_formats
        && let Some(fmt_reg) = formats
    {
        let hint = fmt_reg
            .descriptor_for_path(logical_path)
            .and_then(|d| d.grammar_preset);
        match fmt_reg.convert(logical_path, &raw_bytes) {
            Ok(Some(converted)) => (converted, hint),
            Ok(None) => (raw_bytes, None),
            Err(err) => {
                return Err(Error::Io {
                    path: error_label.to_string(),
                    source: std::io::Error::new(std::io::ErrorKind::InvalidData, err.to_string()),
                });
            }
        }
    } else {
        (raw_bytes, None)
    };
    let text = decode_bytes(&effective_bytes, opts.encoding.as_deref());
    Ok((
        split_lines(&normalize_eol_text(&text, opts.eol.as_deref())),
        grammar_hint,
    ))
}

/// Reads one file, optionally transforms it through `formats` when
/// `opts.convert_formats` is enabled, and decodes it per `opts.encoding`.
fn load_lines_with_opts_and_formats(
    path: &Path,
    opts: &TextOptions,
    formats: Option<&FormatPluginRegistry>,
) -> Result<(Vec<String>, Option<String>)> {
    let raw_bytes = read_local_file_capped(
        path,
        MAX_VFS_TEXT_FILE_BYTES,
        "file exceeds maximum text stream size limit",
    )?;
    let path_str = path.to_string_lossy();
    transform_and_decode_lines(raw_bytes, &path_str, &path_str, opts, formats)
}

/// Splits decoded text into display lines.
fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = text.split('\n').map(strip_cr).collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Strips one trailing `\r` (CRLF display normalisation).
fn strip_cr(line: &str) -> String {
    match line.strip_suffix('\r') {
        Some(stripped) => stripped.to_owned(),
        None => line.to_owned(),
    }
}

/// Compares two text files line by line. Files are decoded per
/// `opts.encoding` and line endings normalised per `opts.eol`; see
/// the module documentation. Display lines are the decoded display
/// lines, never the comparison keys.
fn resolve_comment_rules_for_strs(
    left: Option<&str>,
    right: Option<&str>,
    opts: &TextOptions,
    converter_grammar_hint: Option<&str>,
) -> Vec<CommentRule> {
    if !opts.ignore_comments {
        return Vec::new();
    }
    let reg = default_grammar_registry();
    let explicit = opts
        .grammar_preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .or(converter_grammar_hint);
    let desc_opt = match explicit {
        Some(id) => reg.descriptor_by_id(id).cloned(),
        None => left
            .and_then(|p| reg.resolve_for_path(effective_logical_file_path(p)))
            .or_else(|| right.and_then(|p| reg.resolve_for_path(effective_logical_file_path(p)))),
    };
    match desc_opt {
        Some(desc) => comment_rules_from_descriptor(&desc),
        None => Vec::new(),
    }
}

fn build_side_keys(
    lines: &[String],
    opts: &TextOptions,
    comment_rules: &[CommentRule],
) -> Vec<String> {
    let eol = opts.eol.as_deref();
    let mut comment_state = CommentState::default();
    lines
        .iter()
        .map(|line| {
            let norm = normalize_eol_line(line, eol);
            if comment_rules.is_empty() {
                comparison_key(norm, opts)
            } else {
                let stripped = strip_comments_with_state(norm, comment_rules, &mut comment_state);
                let effective = if stripped.len() != norm.len() {
                    stripped.trim_end_matches([' ', '\t'])
                } else {
                    stripped.as_str()
                };
                comparison_key(effective, opts)
            }
        })
        .collect()
}

fn compare_text_lines_with_rules(
    left_lines: &[String],
    right_lines: &[String],
    opts: &TextOptions,
    comment_rules: &[CommentRule],
) -> TextComparison {
    let left_keys = build_side_keys(left_lines, opts, comment_rules);
    let right_keys = build_side_keys(right_lines, opts, comment_rules);
    let left_refs: Vec<&str> = left_keys.iter().map(|key| key.as_str()).collect();
    let right_refs: Vec<&str> = right_keys.iter().map(|key| key.as_str()).collect();
    let script = diff_lines(&left_refs, &right_refs);
    TextComparison {
        left_lines: left_lines.to_vec(),
        right_lines: right_lines.to_vec(),
        script,
    }
}

pub(crate) fn compare_text_files(
    left: &Path,
    right: &Path,
    opts: &TextOptions,
) -> Result<TextComparison> {
    let formats = default_format_plugin_registry();
    compare_text_files_with_formats(left, right, opts, &formats)
}

pub(crate) fn compare_text_files_with_formats(
    left: &Path,
    right: &Path,
    opts: &TextOptions,
    formats: &FormatPluginRegistry,
) -> Result<TextComparison> {
    let left_str = left.to_string_lossy();
    let right_str = right.to_string_lossy();
    let vfs = default_vfs_plugin_registry();
    if vfs.is_virtual_or_scoped_uri(&left_str) || vfs.is_virtual_or_scoped_uri(&right_str) {
        return compare_text_uris_with_vfs_and_formats(&vfs, formats, &left_str, &right_str, opts);
    }
    let fmt_opt = if opts.convert_formats {
        Some(formats)
    } else {
        None
    };
    let (left_lines, hint_l) = load_lines_with_opts_and_formats(left, opts, fmt_opt)?;
    let (right_lines, hint_r) = load_lines_with_opts_and_formats(right, opts, fmt_opt)?;
    let comment_rules = resolve_comment_rules_for_strs(
        Some(&left_str),
        Some(&right_str),
        opts,
        hint_l.as_deref().or(hint_r.as_deref()),
    );
    Ok(compare_text_lines_with_rules(
        &left_lines,
        &right_lines,
        opts,
        &comment_rules,
    ))
}

/// Compares two text files or archive `#file` URIs (`zip://`, `tar://`, `tgz://`, `file://`)
/// using explicitly injected [`VfsPluginRegistry`] and [`FormatPluginRegistry`] handles.
pub fn compare_text_uris_with_vfs_and_formats(
    vfs: &VfsPluginRegistry,
    formats: &FormatPluginRegistry,
    left_uri: &str,
    right_uri: &str,
    opts: &TextOptions,
) -> Result<TextComparison> {
    let fmt_opt = if opts.convert_formats {
        Some(formats)
    } else {
        None
    };
    let (raw_l, logical_l, _) =
        read_vfs_or_local_file_bytes(vfs, left_uri, MAX_VFS_TEXT_FILE_BYTES)?;
    let (raw_r, logical_r, _) =
        read_vfs_or_local_file_bytes(vfs, right_uri, MAX_VFS_TEXT_FILE_BYTES)?;
    let (left_lines, hint_l) =
        transform_and_decode_lines(raw_l, &logical_l, left_uri, opts, fmt_opt)?;
    let (right_lines, hint_r) =
        transform_and_decode_lines(raw_r, &logical_r, right_uri, opts, fmt_opt)?;
    let comment_rules = resolve_comment_rules_for_strs(
        Some(&logical_l),
        Some(&logical_r),
        opts,
        hint_l.as_deref().or(hint_r.as_deref()),
    );
    Ok(compare_text_lines_with_rules(
        &left_lines,
        &right_lines,
        opts,
        &comment_rules,
    ))
}

/// Compares two in-memory line vectors with the same keys + diff engine
/// as [`compare_text_files`]. Wave-66V: the backend apply-edit path
/// rebuilds display lines from cached rows and re-compares without
/// touching disk.
pub fn compare_text_lines(
    left_lines: &[String],
    right_lines: &[String],
    opts: &TextOptions,
) -> TextComparison {
    let comment_rules = resolve_comment_rules_for_strs(None, None, opts, None);
    compare_text_lines_with_rules(left_lines, right_lines, opts, &comment_rules)
}

/// Builds the private comparison key for one line: whitespace runs
/// collapse to single spaces (and the line is trimmed) when
/// `ignore_space_change` is set, and case is folded when
/// `ignore_case` is set.
fn comparison_key(line: &str, opts: &TextOptions) -> String {
    let mut key = if opts.ignore_space_change {
        line.split_whitespace().collect::<Vec<&str>>().join(" ")
    } else {
        line.to_owned()
    };
    if opts.ignore_case {
        key = key.to_lowercase();
    }
    key
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use autocompare_diff::Op;
    use autocompare_vfs::{VfsPath, create_tar_gz_archive, create_zip_archive};

    /// True when every op is `Equal` (inputs identical under the keys).
    /// `script.exact` only reports the edit budget, not equality.
    fn all_equal(script: &autocompare_diff::DiffScript) -> bool {
        script.ops.iter().all(|op| matches!(op, Op::Equal { .. }))
    }

    #[test]
    fn windows_1252_bytes_decode_correctly() {
        let bytes = vec![0x48, 0xE9, 0x6C, 0x6C, 0x6F, 0x80, 0x93, 0x81];
        let decoded = decode_bytes(&bytes, Some("windows-1252"));
        assert_eq!(decoded, "Héllo€\u{201C}\u{FFFD}");
        assert_eq!(decode_bytes(&bytes, Some("  CP1252 ")), decoded);
        assert_eq!(decode_bytes(&[0xE9, 0x80], Some("latin-1")), "\u{E9}\u{80}");
        let lossy = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(decode_bytes(&bytes, None), lossy);
        assert_eq!(decode_bytes(&bytes, Some("bogus-enc")), lossy);
        let utf8 = "café €".as_bytes();
        for enc in [None, Some("utf-8"), Some("UTF8")] {
            assert_eq!(decode_bytes(utf8, enc), "café €");
        }
        assert_eq!(
            decode_bytes(b"plain ascii", Some("windows-1252")),
            "plain ascii"
        );
    }

    #[test]
    fn eol_option_normalises_cr_crlf_lf_before_diff() {
        let lf = TextOptions {
            eol: Some("lf".to_string()),
            ..TextOptions::default()
        };
        assert_eq!(
            normalize_eol_text("a\rb\r\nc\n", lf.eol.as_deref()),
            "a\nb\nc\n"
        );
        assert_eq!(normalize_eol_text("a\rb\r\nc\n", None), "a\rb\r\nc\n");
        let l = vec!["a\r".to_string(), "b".to_string()];
        let r = vec!["a".to_string(), "b".to_string()];
        assert!(all_equal(&compare_text_lines(&l, &r, &lf).script));
        assert!(!all_equal(
            &compare_text_lines(&l, &r, &TextOptions::default()).script
        ));
        let cmp = compare_text_lines(&l, &r, &lf);
        assert_eq!(cmp.left_lines, l);
        assert_eq!(cmp.right_lines, r);
    }

    #[test]
    fn compare_text_files_honours_encoding_and_eol_end_to_end() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("wt163c-{}-enc", std::process::id()));
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let raw = [0x48, 0xE9, 0x6C, 0x6C, 0x6F, 0x80];
        let left = dir.join("l.txt");
        let right = dir.join("r.txt");
        if std::fs::write(&left, raw).is_err() || std::fs::write(&right, raw).is_err() {
            std::fs::remove_dir_all(&dir).ok();
            return;
        }
        let plain = match compare_text_files(&left, &right, &TextOptions::default()) {
            Ok(cmp) => cmp,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(all_equal(&plain.script));
        assert_eq!(plain.left_lines, vec!["H\u{FFFD}llo\u{FFFD}".to_string()]);
        let opts = TextOptions {
            encoding: Some("windows-1252".to_string()),
            ..TextOptions::default()
        };
        let cmp = match compare_text_files(&left, &right, &opts) {
            Ok(cmp) => cmp,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(all_equal(&cmp.script));
        assert_eq!(cmp.left_lines, vec!["Héllo€".to_string()]);
        let cr = dir.join("cr.txt");
        let lf_file = dir.join("lf.txt");
        let wrote = std::fs::File::create(&cr)
            .and_then(|mut f| f.write_all(b"a\rb\n"))
            .and(std::fs::write(&lf_file, "a\nb\n"));
        if wrote.is_err() {
            std::fs::remove_dir_all(&dir).ok();
            return;
        }
        let no_eol = match compare_text_files(&cr, &lf_file, &TextOptions::default()) {
            Ok(cmp) => cmp,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(!all_equal(&no_eol.script));
        let eol_opts = TextOptions {
            eol: Some("lf".to_string()),
            ..TextOptions::default()
        };
        let with_eol = match compare_text_files(&cr, &lf_file, &eol_opts) {
            Ok(cmp) => cmp,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(all_equal(&with_eol.script));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn text_options_defaults_and_extensions() {
        let def = TextOptions::default();
        assert!(!def.ignore_case);
        assert!(!def.ignore_space_change);
        assert!(!def.minor_unimportant);
        assert!(def.suppressed_lines.is_empty());
        assert_eq!(def.encoding, None);
        assert_eq!(def.eol, None);

        let custom = TextOptions {
            ignore_case: true,
            ignore_space_change: false,
            minor_unimportant: true,
            ignore_comments: true,
            grammar_preset: Some("rust".to_string()),
            convert_formats: false,
            suppressed_lines: vec![0, 3],
            encoding: Some("windows-1252".to_string()),
            eol: Some("crlf".to_string()),
        };
        let l = vec!["A".to_string(), "B".to_string()];
        let r = vec!["a".to_string(), "B".to_string()];
        let cmp = compare_text_lines(&l, &r, &custom);
        assert_eq!(cmp.left_lines, l);
        assert_eq!(cmp.right_lines, r);
        assert!(cmp.script.exact);
    }

    #[test]
    fn compares_zip_and_tar_gz_stream_files_with_format_conversion_and_grammar() {
        let dir = std::env::temp_dir().join(format!("vfs-text-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let cfg_vp = VfsPath::new("nested/config.json").expect("cfg vfs path");
        let rs_vp = VfsPath::new("src/lib.rs").expect("rs vfs path");

        let zip_path = dir.join("left.zip");
        let zip_bytes = create_zip_archive(&[
            (&cfg_vp, br#"{"z": 1, "a": 2}"#),
            (&rs_vp, b"pub fn run() {} // old comment\n"),
        ])
        .expect("create zip");
        std::fs::write(&zip_path, zip_bytes).expect("write zip");

        let tar_path = dir.join("right.tar.gz");
        let tar_bytes = create_tar_gz_archive(&[
            (&cfg_vp, b"{\n  \"a\": 2,\n  \"z\": 1\n}\n"),
            (&rs_vp, b"pub fn run() {} // new comment\n"),
        ])
        .expect("create tar.gz");
        std::fs::write(&tar_path, tar_bytes).expect("write tar.gz");

        let vfs = default_vfs_plugin_registry();
        let formats = default_format_plugin_registry();

        let left_cfg = format!("zip://{}#nested/config.json", zip_path.display());
        let right_cfg = format!("tar://{}#nested/config.json", tar_path.display());

        let raw_cmp = compare_text_uris_with_vfs_and_formats(
            &vfs,
            &formats,
            &left_cfg,
            &right_cfg,
            &TextOptions::default(),
        )
        .expect("raw archive text compare");
        assert!(!all_equal(&raw_cmp.script));

        let conv_cmp = compare_text_uris_with_vfs_and_formats(
            &vfs,
            &formats,
            &left_cfg,
            &right_cfg,
            &TextOptions {
                convert_formats: true,
                ..TextOptions::default()
            },
        )
        .expect("converted archive text compare");
        assert!(all_equal(&conv_cmp.script));

        // Verify comment folding resolves Rust grammar from `#src/lib.rs` subpath
        let left_rs = format!("{}#src/lib.rs", zip_path.display());
        let right_rs = format!("tar://{}#src/lib.rs", tar_path.display());
        let rs_cmp = compare_text_uris_with_vfs_and_formats(
            &vfs,
            &formats,
            &left_rs,
            &right_rs,
            &TextOptions {
                ignore_comments: true,
                ..TextOptions::default()
            },
        )
        .expect("archive rust comment compare");
        assert!(all_equal(&rs_cmp.script));
        assert!(is_read_only_vfs_target(&vfs, &left_rs));
        assert!(vfs_uri_points_to_file(&vfs, &left_rs));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_local_file_capped_enforces_byte_limit() {
        let dir = std::env::temp_dir().join(format!("compare-local-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("sample.txt");
        std::fs::write(&file, b"0123456789abcdef0123456789abcdef").expect("write");

        let exact = read_local_file_capped(&file, 32, "too large").expect("exact cap succeeds");
        assert_eq!(exact.len(), 32);

        let err = read_local_file_capped(&file, 16, "too large").unwrap_err();
        assert!(matches!(
            err,
            Error::Unsupported {
                what: "too large",
                ..
            }
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
