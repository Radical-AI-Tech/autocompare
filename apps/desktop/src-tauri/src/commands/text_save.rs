//! On-disk text conventions preserved by `text_save_side`.
//!
//! The text loader normalizes every side to `Vec<String>` lines (no `\r`, no
//! final newline, decoded to UTF-8). Writing `lines.join("\n")` back would
//! silently convert CRLF files to LF, drop the trailing newline and re-encode
//! UTF-16 / single-byte files as UTF-8. This module detects the conventions of
//! the file being overwritten and re-applies them, refusing to save when the
//! content cannot be written back losslessly.

#![forbid(unsafe_code)]

use std::io::Read;
use std::path::Path;

/// Byte encodings a save can round-trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveEncoding {
    Utf8,
    /// UTF-16 little endian, written with a BOM.
    Utf16Le,
    /// UTF-16 big endian, written with a BOM.
    Utf16Be,
    /// Windows-1252 / ISO-8859-1 single-byte text.
    SingleByte,
}

/// Conventions of the file a save replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiskTextStyle {
    pub crlf: bool,
    pub trailing_newline: bool,
    pub encoding: SaveEncoding,
    /// The existing file already contains U+FFFD after decoding.
    pub has_replacement_char: bool,
}

const CP1252_HIGH: [char; 32] = [
    '€', '\u{FFFD}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{FFFD}', 'Ž',
    '\u{FFFD}', '\u{FFFD}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{FFFD}',
    'ž', 'Ÿ',
];

fn encoding_hint(name: Option<&str>) -> Option<SaveEncoding> {
    match name?.trim().to_ascii_lowercase().as_str() {
        "utf-16le" | "utf16le" => Some(SaveEncoding::Utf16Le),
        "utf-16be" | "utf16be" => Some(SaveEncoding::Utf16Be),
        "iso-8859-1" | "latin-1" | "latin1" | "windows-1252" | "cp1252" | "1252" | "ansi" => {
            Some(SaveEncoding::SingleByte)
        }
        _ => None,
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[a, b]| {
            if little_endian {
                u16::from_le_bytes([a, b])
            } else {
                u16::from_be_bytes([a, b])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

/// Inspects `bytes` (an existing file) using `encoding_override` as a hint.
pub(crate) fn detect_style(bytes: &[u8], encoding_override: Option<&str>) -> DiskTextStyle {
    let encoding = if let Some(hint) = encoding_hint(encoding_override) {
        hint
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        SaveEncoding::Utf16Le
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        SaveEncoding::Utf16Be
    } else if std::str::from_utf8(bytes).is_ok() {
        SaveEncoding::Utf8
    } else {
        SaveEncoding::SingleByte
    };
    let text = match encoding {
        SaveEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        SaveEncoding::Utf16Le => decode_utf16(bytes, true),
        SaveEncoding::Utf16Be => decode_utf16(bytes, false),
        SaveEncoding::SingleByte => bytes.iter().map(|&b| char::from(b)).collect(),
    };
    let crlf_count = text.matches("\r\n").count();
    let lf_count = text.matches('\n').count();
    DiskTextStyle {
        crlf: crlf_count > 0 && crlf_count.saturating_mul(2) >= lf_count,
        trailing_newline: text.ends_with('\n'),
        encoding,
        has_replacement_char: encoding == SaveEncoding::Utf8 && text.contains('\u{FFFD}'),
    }
}

/// Reads the file at `path` (bounded by `max_bytes`) and detects its style.
/// Returns `Ok(None)` when the file does not exist yet.
pub(crate) fn detect_style_on_disk(
    path: &Path,
    encoding_override: Option<&str>,
    max_bytes: u64,
) -> Result<Option<DiskTextStyle>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {} failed: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(max_bytes)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("reading {} failed: {e}", path.display()))?;
    Ok(Some(detect_style(&bytes, encoding_override)))
}

/// Joins `lines` and encodes them following `style` (or plain LF UTF-8 for new files).
///
/// # Errors
///
/// Refuses lossy writes: replacement characters introduced by a lossy decode,
/// or characters the target single-byte encoding cannot represent.
pub(crate) fn render_for_disk(
    lines: &[&str],
    style: Option<DiskTextStyle>,
) -> Result<Vec<u8>, String> {
    let Some(style) = style else {
        return Ok(lines.join("\n").into_bytes());
    };
    let eol = if style.crlf { "\r\n" } else { "\n" };
    let mut text = lines.join(eol);
    if style.trailing_newline && !lines.is_empty() {
        text.push_str(eol);
    }
    if style.encoding != SaveEncoding::SingleByte
        && !style.has_replacement_char
        && text.contains('\u{FFFD}')
    {
        return Err(
            "the file was decoded with the wrong encoding (contains U+FFFD); \
             pick the correct encoding in Rules > Format before saving"
                .to_string(),
        );
    }
    match style.encoding {
        SaveEncoding::Utf8 => Ok(text.into_bytes()),
        SaveEncoding::Utf16Le | SaveEncoding::Utf16Be => {
            let le = style.encoding == SaveEncoding::Utf16Le;
            let body = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
            let mut out = Vec::with_capacity(body.len().saturating_mul(2).saturating_add(2));
            out.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
            for unit in body.encode_utf16() {
                out.extend_from_slice(&if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            Ok(out)
        }
        SaveEncoding::SingleByte => {
            let mut out = Vec::with_capacity(text.len());
            for ch in text.chars() {
                let code = u32::from(ch);
                let byte = if code < 0x80 || (0xA0..=0xFF).contains(&code) {
                    u8::try_from(code).ok()
                } else {
                    CP1252_HIGH
                        .iter()
                        .position(|&c| c == ch && c != '\u{FFFD}')
                        .and_then(|i| u8::try_from(i).ok())
                        .map(|i| i.wrapping_add(0x80))
                };
                match byte {
                    Some(b) => out.push(b),
                    None => {
                        return Err(format!(
                            "character {ch:?} cannot be saved in the file's single-byte encoding"
                        ));
                    }
                }
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn roundtrip(original: &[u8], hint: Option<&str>, lines: &[&str]) -> Vec<u8> {
        render_for_disk(lines, Some(detect_style(original, hint))).unwrap()
    }

    #[test]
    fn preserves_crlf_and_trailing_newline() {
        let out = roundtrip(b"a\r\nb\r\n", None, &["a", "B"]);
        assert_eq!(out, b"a\r\nB\r\n");
    }

    #[test]
    fn preserves_lf_without_trailing_newline() {
        assert_eq!(roundtrip(b"a\nb", None, &["x", "y"]), b"x\ny");
    }

    #[test]
    fn new_files_use_plain_lf_utf8() {
        assert_eq!(render_for_disk(&["a", "b"], None).unwrap(), b"a\nb");
    }

    #[test]
    fn preserves_utf16le_with_bom() {
        let mut original = vec![0xFF, 0xFE];
        for u in "hi\r\n".encode_utf16() {
            original.extend_from_slice(&u.to_le_bytes());
        }
        let out = roundtrip(&original, None, &["yo"]);
        let mut expected = vec![0xFF, 0xFE];
        for u in "yo\r\n".encode_utf16() {
            expected.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn preserves_cp1252_bytes() {
        let original = [b'c', b'a', b'f', 0xE9, b' ', 0x80, b'\n'];
        let out = roundtrip(&original, Some("windows-1252"), &["café €"]);
        assert_eq!(out, original);
    }

    #[test]
    fn refuses_lossy_utf8_decode() {
        let style = detect_style(b"ok\n", None);
        assert!(render_for_disk(&["bad \u{FFFD}"], Some(style)).is_err());
    }

    #[test]
    fn refuses_unrepresentable_single_byte_chars() {
        let style = detect_style(&[0xE9, b'\n'], Some("latin1"));
        assert!(render_for_disk(&["日本"], Some(style)).is_err());
    }
}
