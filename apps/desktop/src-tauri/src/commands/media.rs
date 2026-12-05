//! Media (picture + audio) compare IPC commands.
//!
//! Powered by `autocompare_diff` for real pixel-decoded PNG/BMP/PPM
//! comparison (with diff bounding box and PNG heatmap generation) and
//! WAV/MP3 audio comparison with ID3/FLAC/MP4/AAC metadata tag diffs.
//!
//! # Bounded-payload rule
//!
//! [`PictureSummary::samples`] and [`AudioSummary::diff_windows`] are
//! downsampled to at most [`MAX_DIFF_SAMPLES`] entries; longer runs set
//! `truncated` instead of growing the payload. Encoded PNG heatmaps are
//! capped at [`MAX_HEATMAP_BYTES`] bytes. Every handler returns errors
//! as [`String`] and never panics.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};

use autocompare_compare::{MAX_VFS_TEXT_FILE_BYTES, read_vfs_or_local_file_bytes};
use autocompare_diff::media_tags::{diff_media_tags, read_media_tags};
use autocompare_diff::{
    PcmAudio, PictureOptions as DiffPictureOptions, decode_audio, decode_image,
    diff_pictures_with_options, encode_png, picture_heatmap_with_options,
};
use autocompare_vfs_api::VfsPluginRegistry;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::AppState;

/// Maximum diff-sample entries returned over IPC. Longer runs set the
/// DTO's `truncated` flag instead of growing the payload.
pub const MAX_DIFF_SAMPLES: usize = 256;

/// Maximum raw PNG heatmap size (1 MiB) encoded inline over IPC.
const MAX_HEATMAP_BYTES: usize = 1024 * 1024;

/// Counter for opaque compare receipts (process-unique, never reused).
static NEXT_RECEIPT: AtomicU64 = AtomicU64::new(1);

/// PNG file signature; used to sniff decodable pictures and read
/// dimensions without a decoder.
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// One downsampled differing byte. Mirrors `ipc/media.ts`
/// `ByteDiffSample`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByteDiffSample {
    /// Byte offset into both files.
    pub offset: u64,
    /// Byte value on the left at `offset`.
    pub left: u8,
    /// Byte value on the right at `offset`.
    pub right: u8,
}

/// Bounded picture-comparison summary. Mirrors `ipc/media.ts`
/// `PictureSummary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PictureSummary {
    /// Opaque receipt for this comparison.
    pub receipt: String,
    /// True when both pictures are identical (pixel-identical when decoded,
    /// else byte-identical).
    pub identical: bool,
    /// Sniffed container: `"png"`, `"bmp"`, `"ppm"`, or `"unknown"`.
    pub format: String,
    /// Left image width in pixels.
    pub width_l: u32,
    /// Left image height in pixels.
    pub height_l: u32,
    /// Right image width in pixels.
    pub width_r: u32,
    /// Right image height in pixels.
    pub height_r: u32,
    /// Left file size in bytes.
    pub size_l: u64,
    /// Right file size in bytes.
    pub size_r: u64,
    /// Similarity score in `[0.0, 1.0]` (pixel overlap similarity when
    /// decoded, else byte similarity).
    pub score: f64,
    /// Differing byte positions plus the length tail, if any.
    pub differing_bytes: u64,
    /// Longer file length.
    pub total_bytes: u64,
    /// Downsampled differing byte offsets, at most [`MAX_DIFF_SAMPLES`].
    pub samples: Vec<ByteDiffSample>,
    /// True when differing byte positions exceeded the sample cap.
    pub truncated: bool,
    /// True when both sides decoded to real RGBA pixels via `autocompare_diff`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_decoded: Option<bool>,
    /// Number of differing pixels over the overlapping region (when decoded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differing_pixels: Option<u64>,
    /// Total overlapping pixels compared (when decoded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_pixels: Option<u64>,
    /// Inclusive bounding box `[min_x, min_y, max_x, max_y]` of differing pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[u32; 4]>,
    /// Base64-encoded PNG heatmap highlighting differing pixels in red.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatmap_png_base64: Option<String>,
}

/// One downsampled differing 10 ms audio window. Mirrors
/// `ipc/media.ts` `AudioDiffWindow`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDiffWindow {
    /// 10 ms window index into the common duration.
    pub window: u64,
    /// Window start in seconds.
    pub at_seconds: f64,
}

/// One metadata tag comparison row (ID3/FLAC/MP4/AAC). Mirrors `ipc/media.ts`
/// `AudioTagDiff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTagDiff {
    pub field: String,
    pub left: Option<String>,
    pub right: Option<String>,
    /// `"same"` | `"different"` | `"leftOnly"` | `"rightOnly"`.
    pub status: String,
}

/// Bounded audio-comparison summary. Mirrors `ipc/media.ts`
/// `AudioSummary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSummary {
    /// Opaque receipt for this comparison.
    pub receipt: String,
    /// True when streams match within `tolerance` over equal lengths.
    pub identical: bool,
    /// True when sample rates or channels differ.
    pub config_mismatch: bool,
    /// Left sample rate in Hz.
    pub sample_rate_l: u32,
    /// Right sample rate in Hz.
    pub sample_rate_r: u32,
    /// Left channel count.
    pub channels_l: u16,
    /// Right channel count.
    pub channels_r: u16,
    /// Left duration in seconds.
    pub duration_l: f64,
    /// Right duration in seconds.
    pub duration_r: f64,
    /// Applied amplitude tolerance, echoed back.
    pub tolerance: f32,
    /// 10 ms windows over the common duration.
    pub windows_total: u64,
    /// Windows containing at least one differing sample.
    pub windows_differing: u64,
    /// Seconds into the stream of the first differing frame, if any.
    pub first_diff_at: Option<f64>,
    /// Fraction of equal frames over the common duration, in `[0.0, 1.0]`.
    pub score: f64,
    /// Downsampled differing windows, at most [`MAX_DIFF_SAMPLES`].
    pub diff_windows: Vec<AudioDiffWindow>,
    /// True when differing windows exceeded the sample cap.
    pub truncated: bool,
    /// Sniffed container label (`"WAV"`, `"MP3"`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_format: Option<String>,
    /// Decoded metadata tag differences (ID3/FLAC/MP4/AAC), when present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag_diffs: Vec<AudioTagDiff>,
}

/// Minted receipt ids are process-unique (`pic-<n>` / `aud-<n>`).
fn next_receipt(prefix: &str) -> String {
    let n = NEXT_RECEIPT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{n}")
}

/// Big-endian `u32` at `at`, or `None` when out of bounds.
fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b0 = bytes.get(at).copied()?;
    let b1 = bytes.get(at.saturating_add(1)).copied()?;
    let b2 = bytes.get(at.saturating_add(2)).copied()?;
    let b3 = bytes.get(at.saturating_add(3)).copied()?;
    Some(u32::from_be_bytes([b0, b1, b2, b3]))
}

/// PNG dimensions from the `IHDR` chunk, or `None` when not a PNG.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(PNG_MAGIC) {
        return None;
    }
    let is_ihdr = bytes
        .get(12..16)
        .is_some_and(|tag| tag == b"IHDR".as_slice());
    if !is_ihdr {
        return None;
    }
    let width = be_u32(bytes, 16)?;
    let height = be_u32(bytes, 20)?;
    Some((width, height))
}

/// Container sniff for the picture summary.
fn sniff_format(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(PNG_MAGIC) {
        "png"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else if bytes.starts_with(b"P6") {
        "ppm"
    } else {
        "unknown"
    }
}

/// Container sniff for audio streams.
fn sniff_audio_format(left: &[u8], right: &[u8]) -> Option<String> {
    let one = |b: &[u8]| -> Option<&'static str> {
        if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE".as_slice()) {
            Some("WAV")
        } else if b.starts_with(b"ID3")
            || (b.first() == Some(&0xFF) && b.get(1).is_some_and(|second| (second & 0xE0) == 0xE0))
        {
            Some("MP3")
        } else if b.starts_with(b"fLaC") {
            Some("FLAC")
        } else {
            None
        }
    };
    match (one(left), one(right)) {
        (Some(l), Some(r)) if l == r => Some(l.to_string()),
        (Some(l), Some(r)) => Some(format!("{l} / {r}")),
        (Some(l), None) | (None, Some(l)) => Some(l.to_string()),
        (None, None) => None,
    }
}

/// Standard RFC 4648 base64 encoder (zero dependencies, zero panics).
fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3).saturating_mul(4));
    for chunk in input.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        let c0 = TABLE
            .get(((triple >> 18) & 0x3F) as usize)
            .copied()
            .unwrap_or(b'=');
        let c1 = TABLE
            .get(((triple >> 12) & 0x3F) as usize)
            .copied()
            .unwrap_or(b'=');
        out.push(c0 as char);
        out.push(c1 as char);
        if chunk.len() > 1 {
            let c2 = TABLE
                .get(((triple >> 6) & 0x3F) as usize)
                .copied()
                .unwrap_or(b'=');
            out.push(c2 as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            let c3 = TABLE.get((triple & 0x3F) as usize).copied().unwrap_or(b'=');
            out.push(c3 as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Compares two picture files and returns a bounded summary.
///
/// Decodes real PNG/BMP/PPM pixels via `autocompare_diff` to compute
/// pixel-level similarity, difference bounding box, and an inline PNG
/// difference heatmap. Falls back cleanly to byte-level comparison when
/// either file is an undecodable/synthetic payload.
/// Core picture comparison backed by an injected [`VfsPluginRegistry`].
pub fn picture_compare_in(
    vfs_reg: &VfsPluginRegistry,
    left: String,
    right: String,
    tolerance: Option<f32>,
) -> Result<PictureSummary, String> {
    if left.is_empty() {
        return Err("left path must not be empty".to_string());
    }
    if right.is_empty() {
        return Err("right path must not be empty".to_string());
    }
    let tol = tolerance.unwrap_or(0.0);
    if tol < 0.0 || !tol.is_finite() {
        return Err("tolerance must be a finite number >= 0".to_string());
    }
    let (left_bytes, _, _) = read_vfs_or_local_file_bytes(vfs_reg, &left, MAX_VFS_TEXT_FILE_BYTES)
        .map_err(|e| e.to_string())?;
    let (right_bytes, _, _) =
        read_vfs_or_local_file_bytes(vfs_reg, &right, MAX_VFS_TEXT_FILE_BYTES)
            .map_err(|e| e.to_string())?;
    Ok(summarize_picture(&left_bytes, &right_bytes, tol))
}

#[tauri::command]
pub fn picture_compare(
    state: State<'_, AppState>,
    left: String,
    right: String,
    tolerance: Option<f32>,
) -> Result<PictureSummary, String> {
    picture_compare_in(state.vfs(), left, right, tolerance)
}

/// Byte distance under tolerance: `0.0` is exact equality; anything `<= tol` counts as equal.
fn bytes_differ(a: u8, b: u8, tol: f32) -> bool {
    if a == b {
        return false;
    }
    (f32::from(a) - f32::from(b)).abs() > tol
}

/// Bounded picture summary over two byte buffers, upgrading to real pixel
/// diff + heatmap when both buffers decode via `autocompare_diff::decode_image`.
fn summarize_picture(left: &[u8], right: &[u8], tol: f32) -> PictureSummary {
    let mut differing_overlap: u64 = 0;
    for pair in left.iter().zip(right.iter()) {
        if bytes_differ(*pair.0, *pair.1, tol) {
            differing_overlap = differing_overlap.saturating_add(1);
        }
    }
    let len_tail = left.len().abs_diff(right.len()) as u64;
    let differing_bytes = differing_overlap.saturating_add(len_tail);
    let total_bytes = left.len().max(right.len()) as u64;
    let byte_score = if total_bytes == 0 {
        1.0
    } else {
        (total_bytes.saturating_sub(differing_bytes) as f64) / (total_bytes as f64)
    };

    // Downsample differing byte offsets uniformly to the IPC cap.
    let stride = differing_overlap.div_ceil(MAX_DIFF_SAMPLES as u64).max(1);
    let mut seen: u64 = 0;
    let mut samples = Vec::new();
    for (index, pair) in left.iter().zip(right.iter()).enumerate() {
        if !bytes_differ(*pair.0, *pair.1, tol) {
            continue;
        }
        if seen.is_multiple_of(stride)
            && let (Some(l), Some(r)) = (left.get(index), right.get(index))
        {
            samples.push(ByteDiffSample {
                offset: index as u64,
                left: *l,
                right: *r,
            });
        }
        seen = seen.saturating_add(1);
    }
    let truncated = (samples.len() as u64) < differing_overlap;

    let fmt_l = sniff_format(left);
    let fmt_r = sniff_format(right);
    let format = if fmt_l == fmt_r { fmt_l } else { "unknown" };

    // Upgrade to pixel-accurate comparison + heatmap when both images decode.
    if let (Some(img_l), Some(img_r)) = (decode_image(left), decode_image(right)) {
        let tol_u8 = tol.round().clamp(0.0, 255.0) as u8;
        let opts = DiffPictureOptions {
            tolerance: tol_u8,
            channel_range: 0,
        };
        let diff = diff_pictures_with_options(&img_l, &img_r, &opts);
        let heatmap_png_base64 = encode_png(&picture_heatmap_with_options(&img_l, &img_r, &opts))
            .filter(|png| png.len() <= MAX_HEATMAP_BYTES)
            .map(|png| encode_base64(&png));
        let pixel_score = if diff.total == 0 {
            if diff.identical { 1.0 } else { 0.0 }
        } else {
            (1.0_f64 - diff.differ_ratio()).clamp(0.0, 1.0)
        };
        return PictureSummary {
            receipt: next_receipt("pic"),
            identical: diff.identical,
            format: format.to_string(),
            width_l: diff.width_l,
            height_l: diff.height_l,
            width_r: diff.width_r,
            height_r: diff.height_r,
            size_l: left.len() as u64,
            size_r: right.len() as u64,
            score: pixel_score,
            differing_bytes,
            total_bytes,
            samples,
            truncated,
            pixel_decoded: Some(true),
            differing_pixels: Some(diff.differing),
            total_pixels: Some(diff.total),
            bbox: diff.bbox.map(|(x0, y0, x1, y1)| [x0, y0, x1, y1]),
            heatmap_png_base64,
        };
    }

    let (width_l, height_l) = png_dimensions(left).unwrap_or((0, 0));
    let (width_r, height_r) = png_dimensions(right).unwrap_or((0, 0));

    PictureSummary {
        receipt: next_receipt("pic"),
        identical: differing_bytes == 0,
        format: format.to_string(),
        width_l,
        height_l,
        width_r,
        height_r,
        size_l: left.len() as u64,
        size_r: right.len() as u64,
        score: byte_score,
        differing_bytes,
        total_bytes,
        samples,
        truncated,
        pixel_decoded: None,
        differing_pixels: None,
        total_pixels: None,
        bbox: None,
        heatmap_png_base64: None,
    }
}

/// Extracts metadata tag diffs from two raw audio byte buffers (ID3/FLAC/MP4/AAC).
fn extract_audio_tag_diffs(left_bytes: &[u8], right_bytes: &[u8]) -> Vec<AudioTagDiff> {
    let left_tags = read_media_tags(left_bytes);
    let right_tags = read_media_tags(right_bytes);
    if left_tags.is_none() && right_tags.is_none() {
        return Vec::new();
    }
    let l = left_tags.unwrap_or_default();
    let r = right_tags.unwrap_or_default();
    let diff = diff_media_tags(&l, &r);
    let mut rows = Vec::new();
    for (field, lv, rv) in diff.differing {
        rows.push(AudioTagDiff {
            field,
            left: Some(lv),
            right: Some(rv),
            status: "different".to_string(),
        });
    }
    for (field, lv) in diff.left_only {
        rows.push(AudioTagDiff {
            field,
            left: Some(lv),
            right: None,
            status: "leftOnly".to_string(),
        });
    }
    for (field, rv) in diff.right_only {
        rows.push(AudioTagDiff {
            field,
            left: None,
            right: Some(rv),
            status: "rightOnly".to_string(),
        });
    }
    for (field, val) in diff.matching {
        rows.push(AudioTagDiff {
            field,
            left: Some(val.clone()),
            right: Some(val),
            status: "same".to_string(),
        });
    }
    rows
}

/// Compares two audio files (WAV or MP3) with an amplitude tolerance and
/// returns a bounded summary plus decoded metadata tag diffs.
/// Core audio comparison backed by an injected [`VfsPluginRegistry`].
pub fn audio_compare_in(
    vfs_reg: &VfsPluginRegistry,
    left: String,
    right: String,
    tolerance: Option<f32>,
) -> Result<AudioSummary, String> {
    if left.is_empty() {
        return Err("left path must not be empty".to_string());
    }
    if right.is_empty() {
        return Err("right path must not be empty".to_string());
    }
    let tol = tolerance.unwrap_or(0.0);
    if tol < 0.0 || !tol.is_finite() {
        return Err("tolerance must be a finite number >= 0".to_string());
    }
    let (left_bytes, _, _) = read_vfs_or_local_file_bytes(vfs_reg, &left, MAX_VFS_TEXT_FILE_BYTES)
        .map_err(|e| e.to_string())?;
    let (right_bytes, _, _) =
        read_vfs_or_local_file_bytes(vfs_reg, &right, MAX_VFS_TEXT_FILE_BYTES)
            .map_err(|e| e.to_string())?;
    let left_pcm =
        decode_audio(&left_bytes).ok_or_else(|| format!("{left}: not a decodable WAV or MP3"))?;
    let right_pcm =
        decode_audio(&right_bytes).ok_or_else(|| format!("{right}: not a decodable WAV or MP3"))?;
    let audio_format = sniff_audio_format(&left_bytes, &right_bytes);
    let tag_diffs = extract_audio_tag_diffs(&left_bytes, &right_bytes);
    Ok(summarize_pcm_audio(
        &left_pcm,
        &right_pcm,
        tol,
        audio_format,
        tag_diffs,
    ))
}

#[tauri::command]
pub fn audio_compare(
    state: State<'_, AppState>,
    left: String,
    right: String,
    tolerance: Option<f32>,
) -> Result<AudioSummary, String> {
    audio_compare_in(state.vfs(), left, right, tolerance)
}

/// Bounded audio summary over two decoded PCM streams (WAV or MP3).
fn summarize_pcm_audio(
    left: &PcmAudio,
    right: &PcmAudio,
    tolerance: f32,
    audio_format: Option<String>,
    tag_diffs: Vec<AudioTagDiff>,
) -> AudioSummary {
    let channels_l = left.channels.max(1);
    let channels_r = right.channels.max(1);
    let frames_l = (left.samples.len() as u64).saturating_div(u64::from(channels_l));
    let frames_r = (right.samples.len() as u64).saturating_div(u64::from(channels_r));
    let duration_l = if left.sample_rate > 0 {
        (frames_l as f64) / f64::from(left.sample_rate)
    } else {
        0.0
    };
    let duration_r = if right.sample_rate > 0 {
        (frames_r as f64) / f64::from(right.sample_rate)
    } else {
        0.0
    };
    let config_mismatch = left.sample_rate != right.sample_rate || left.channels != right.channels;
    if config_mismatch {
        return AudioSummary {
            receipt: next_receipt("aud"),
            identical: false,
            config_mismatch: true,
            sample_rate_l: left.sample_rate,
            sample_rate_r: right.sample_rate,
            channels_l: left.channels,
            channels_r: right.channels,
            duration_l,
            duration_r,
            tolerance,
            windows_total: 0,
            windows_differing: 0,
            first_diff_at: None,
            score: 0.0,
            diff_windows: Vec::new(),
            truncated: false,
            audio_format,
            tag_diffs,
        };
    }

    let channels = u64::from(channels_l);
    let common_frames = frames_l.min(frames_r);
    let frames_per_window = u64::from(left.sample_rate).saturating_div(100).max(1);
    let windows_total = common_frames.saturating_div(frames_per_window);

    let mut first_frame: Option<u64> = None;
    let mut differing_frames: u64 = 0;
    let mut differing_windows: Vec<u64> = Vec::new();

    for frame in 0..common_frames {
        let base_idx = usize::try_from(frame.saturating_mul(channels)).unwrap_or(usize::MAX);
        let mut frame_differs = false;
        for ch in 0..channels {
            let idx = base_idx.saturating_add(usize::try_from(ch).unwrap_or(usize::MAX));
            match (left.samples.get(idx), right.samples.get(idx)) {
                (Some(&l), Some(&r)) => {
                    if l != r && (l - r).abs() > tolerance {
                        frame_differs = true;
                        break;
                    }
                }
                _ => {
                    frame_differs = true;
                    break;
                }
            }
        }
        if frame_differs {
            differing_frames = differing_frames.saturating_add(1);
            if first_frame.is_none() {
                first_frame = Some(frame);
            }
            let window = frame.saturating_div(frames_per_window);
            let is_new = differing_windows
                .last()
                .copied()
                .is_none_or(|last| last != window);
            if is_new {
                differing_windows.push(window);
            }
        }
    }

    let rate_f = f64::from(left.sample_rate);
    let first_diff_at = match first_frame {
        Some(f) if rate_f > 0.0 => Some((f as f64) / rate_f),
        _ => None,
    };
    let identical = first_frame.is_none() && frames_l == frames_r;
    let score = if common_frames == 0 {
        if identical { 1.0 } else { 0.0 }
    } else {
        ((common_frames.saturating_sub(differing_frames)) as f64) / (common_frames as f64)
    };
    let stride = (differing_windows.len() as u64)
        .div_ceil(MAX_DIFF_SAMPLES as u64)
        .max(1);
    let mut diff_windows = Vec::new();
    for (index, window) in differing_windows.iter().enumerate() {
        if (index as u64).is_multiple_of(stride) {
            let at_seconds = if rate_f > 0.0 {
                (window.saturating_mul(frames_per_window) as f64) / rate_f
            } else {
                0.0
            };
            diff_windows.push(AudioDiffWindow {
                window: *window,
                at_seconds,
            });
        }
    }
    let truncated = (diff_windows.len() as u64) < (differing_windows.len() as u64);

    AudioSummary {
        receipt: next_receipt("aud"),
        identical,
        config_mismatch: false,
        sample_rate_l: left.sample_rate,
        sample_rate_r: right.sample_rate,
        channels_l: left.channels,
        channels_r: right.channels,
        duration_l,
        duration_r,
        tolerance,
        windows_total,
        windows_differing: differing_windows.len() as u64,
        first_diff_at,
        score,
        diff_windows,
        truncated,
        audio_format,
        tag_diffs,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use autocompare_diff::RgbaImage;
    use autocompare_vfs::{
        VfsPath, create_tar_gz_archive, create_zip_archive, default_vfs_plugin_registry,
    };

    fn picture_compare(
        left: String,
        right: String,
        tolerance: Option<f32>,
    ) -> Result<PictureSummary, String> {
        picture_compare_in(&default_vfs_plugin_registry(), left, right, tolerance)
    }

    fn audio_compare(
        left: String,
        right: String,
        tolerance: Option<f32>,
    ) -> Result<AudioSummary, String> {
        audio_compare_in(&default_vfs_plugin_registry(), left, right, tolerance)
    }

    #[test]
    fn picture_and_audio_compare_stream_zip_and_tar_gz_archives() {
        let dir = std::env::temp_dir().join(format!("media-vfs-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let img_l = RgbaImage {
            width: 2,
            height: 2,
            pixels: [20u8, 40, 60, 255].repeat(4),
        };
        let mut px_r = img_l.pixels.clone();
        px_r[0] = 220;
        let img_r = RgbaImage {
            width: 2,
            height: 2,
            pixels: px_r,
        };
        let png_l = encode_png(&img_l).expect("png l");
        let png_r = encode_png(&img_r).expect("png r");
        let wav_l = mono_wav(8000, &[0, 1000, -1000, 400]);
        let wav_r = mono_wav(8000, &[0, 4000, -1000, 400]);

        let pic_vp = VfsPath::new("assets/logo.png").expect("pic vp");
        let aud_vp = VfsPath::new("assets/chime.wav").expect("aud vp");
        let zip_path = dir.join("left.zip");
        let tar_path = dir.join("right.tar.gz");
        std::fs::write(
            &zip_path,
            create_zip_archive(&[(&pic_vp, &png_l), (&aud_vp, &wav_l)]).expect("zip"),
        )
        .expect("write zip");
        std::fs::write(
            &tar_path,
            create_tar_gz_archive(&[(&pic_vp, &png_r), (&aud_vp, &wav_r)]).expect("tar"),
        )
        .expect("write tar");

        let vfs = default_vfs_plugin_registry();
        let pic_res = picture_compare_in(
            &vfs,
            format!("zip://{}#assets/logo.png", zip_path.display()),
            format!("tar://{}#assets/logo.png", tar_path.display()),
            None,
        )
        .expect("vfs picture compare");
        assert!(!pic_res.identical);
        assert_eq!(pic_res.differing_pixels, Some(1));

        let aud_res = audio_compare_in(
            &vfs,
            format!("zip://{}#assets/chime.wav", zip_path.display()),
            format!("tar://{}#assets/chime.wav", tar_path.display()),
            None,
        )
        .expect("vfs audio compare");
        assert!(!aud_res.identical);
        assert_eq!(aud_res.audio_format.as_deref(), Some("WAV"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("wave1d-media-tests");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write");
        path
    }

    /// Minimal PNG-ish file: real magic + IHDR (width/height) + payload.
    fn fake_png(width: u32, height: u32, payload_byte: u8, payload_len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(PNG_MAGIC);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 2, 0, 0, 0]);
        out.extend_from_slice(&[0u8; 4]);
        out.extend(std::iter::repeat_n(payload_byte, payload_len));
        out
    }

    /// Minimal 16-bit mono WAV.
    fn mono_wav(rate: u32, samples: &[i16]) -> Vec<u8> {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        let data_len = samples.len().saturating_mul(2) as u32;
        wav.extend_from_slice(&data_len.saturating_add(36).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&rate.saturating_mul(2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    #[test]
    fn picture_missing_files_error() {
        let err = picture_compare(
            "/definitely/missing/left-1d.png".to_string(),
            "/definitely/missing/right-1d.png".to_string(),
            None,
        )
        .expect_err("missing files must fail");
        assert!(err.contains("path not found"), "unexpected: {err}");
    }

    #[test]
    fn picture_empty_paths_rejected() {
        assert!(picture_compare(String::new(), "b".to_string(), None).is_err());
        assert!(picture_compare("a".to_string(), String::new(), None).is_err());
    }

    #[test]
    fn picture_identical_and_round_trip() {
        let bytes = fake_png(4, 4, 0xAB, 64);
        let left = write_temp("pic-a.png", &bytes);
        let right = write_temp("pic-b.png", &bytes);
        let summary = picture_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect("identical compare");
        assert!(summary.identical);
        assert_eq!(summary.score, 1.0);
        assert_eq!(summary.differing_bytes, 0);
        assert!(!summary.truncated);
        assert!(summary.samples.is_empty());
        assert_eq!(summary.format, "png");
        assert_eq!((summary.width_l, summary.height_l), (4, 4));
        let json = serde_json::to_string(&summary).expect("serialize");
        let back: PictureSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(summary, back);
    }

    #[test]
    fn picture_pixel_decode_and_heatmap_on_real_png() {
        let mut pixels_l = [40u8, 80, 120, 255].repeat(16);
        let mut pixels_r = pixels_l.clone();
        // Flip pixel (1, 2) => index (2 * 4 + 1) * 4 = 36
        pixels_r[36] = 200;
        let img_l = RgbaImage {
            width: 4,
            height: 4,
            pixels: std::mem::take(&mut pixels_l),
        };
        let img_r = RgbaImage {
            width: 4,
            height: 4,
            pixels: pixels_r,
        };
        let left = write_temp("real-l.png", &encode_png(&img_l).expect("encode left"));
        let right = write_temp("real-r.png", &encode_png(&img_r).expect("encode right"));
        let summary = picture_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect("real png compare");
        assert!(!summary.identical);
        assert_eq!(summary.pixel_decoded, Some(true));
        assert_eq!(summary.differing_pixels, Some(1));
        assert_eq!(summary.total_pixels, Some(16));
        assert_eq!(summary.bbox, Some([1, 2, 1, 2]));
        assert!(
            summary
                .heatmap_png_base64
                .as_ref()
                .is_some_and(|b| b.len() > 20)
        );
        assert!((summary.score - 15.0 / 16.0).abs() < 1e-6);

        // With high tolerance (200), pixel diff merges to identical.
        let relaxed = picture_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            Some(200.0),
        )
        .expect("relaxed real png compare");
        assert!(relaxed.identical);
        assert_eq!(relaxed.differing_pixels, Some(0));
    }

    #[test]
    fn picture_differs_and_caps_samples() {
        let left_bytes = fake_png(8, 8, 0x00, 512);
        let right_bytes = fake_png(8, 8, 0xFF, 512);
        let left = write_temp("pic-c.png", &left_bytes);
        let right = write_temp("pic-d.png", &right_bytes);
        let summary = picture_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect("differing compare");
        assert!(!summary.identical);
        assert!(summary.score < 1.0 && summary.score >= 0.0);
        assert!(summary.differing_bytes > 0);
        assert!(summary.samples.len() <= MAX_DIFF_SAMPLES);
        assert!(summary.truncated);
        assert_eq!(summary.samples.len(), MAX_DIFF_SAMPLES);
        let json = serde_json::to_string(&summary).expect("serialize");
        let back: PictureSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(summary, back);
    }

    #[test]
    fn picture_tolerance_merges_near_bytes() {
        let mut right_bytes = fake_png(4, 4, 0xAB, 64);
        let last = right_bytes.len() - 1;
        right_bytes[last] = right_bytes[last].wrapping_add(1);
        let left = write_temp("pic-tol-l.png", &fake_png(4, 4, 0xAB, 64));
        let right = write_temp("pic-tol-r.png", &right_bytes);
        let l = left.to_string_lossy().to_string();
        let r = right.to_string_lossy().to_string();
        let strict = picture_compare(l.clone(), r.clone(), None).expect("strict compare");
        assert!(!strict.identical);
        assert_eq!(strict.differing_bytes, 1);
        let relaxed = picture_compare(l, r, Some(1.0)).expect("relaxed compare");
        assert!(relaxed.identical);
        assert_eq!(relaxed.differing_bytes, 0);
        assert_eq!(relaxed.score, 1.0);
    }

    #[test]
    fn picture_rejects_bad_tolerance() {
        let bytes = fake_png(4, 4, 0xAB, 8);
        let left = write_temp("pic-badtol.png", &bytes);
        let l = left.to_string_lossy().to_string();
        assert!(picture_compare(l.clone(), l.clone(), Some(-1.0)).is_err());
        assert!(picture_compare(l.clone(), l.clone(), Some(f32::NAN)).is_err());
        assert!(picture_compare(l.clone(), l, Some(f32::INFINITY)).is_err());
    }

    #[test]
    fn png_dimensions_sniff() {
        let bytes = fake_png(16, 32, 0, 8);
        assert_eq!(png_dimensions(&bytes), Some((16, 32)));
        assert_eq!(png_dimensions(b"not a png"), None);
        assert_eq!(png_dimensions(&bytes[..10]), None);
    }

    #[test]
    fn audio_missing_files_error() {
        let err = audio_compare(
            "/definitely/missing/left-1d.wav".to_string(),
            "/definitely/missing/right-1d.wav".to_string(),
            None,
        )
        .expect_err("missing files must fail");
        assert!(err.contains("path not found"), "unexpected: {err}");
    }

    #[test]
    fn audio_rejects_bad_tolerance() {
        let left = write_temp("tol-l.wav", &mono_wav(8000, &[0, 0]));
        let l = left.to_string_lossy().to_string();
        assert!(audio_compare(l.clone(), l.clone(), Some(-1.0)).is_err());
        assert!(audio_compare(l.clone(), l.clone(), Some(f32::NAN)).is_err());
        assert!(audio_compare(l.clone(), l, Some(f32::INFINITY)).is_err());
    }

    #[test]
    fn audio_rejects_non_wav() {
        let left = write_temp("notaudio.bin", b"this is not audio");
        let right = write_temp("notaudio2.bin", b"neither is this");
        let err = audio_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect_err("non-WAV must fail");
        assert!(err.contains("not a decodable WAV"), "unexpected: {err}");
    }

    #[test]
    fn audio_identical_and_tolerance() {
        let samples = [0i16, 1000, -1000, 8000];
        let left = write_temp("aud-l.wav", &mono_wav(8000, &samples));
        let right = write_temp("aud-r.wav", &mono_wav(8000, &samples));
        let same = audio_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect("identical compare");
        assert!(same.identical);
        assert!(!same.config_mismatch);
        assert_eq!(same.score, 1.0);
        assert_eq!(same.first_diff_at, None);
        assert_eq!(same.audio_format.as_deref(), Some("WAV"));
        let json = serde_json::to_string(&same).expect("serialize");
        let back: AudioSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(same, back);

        let mut drifted = samples;
        drifted[1] = drifted[1].saturating_add(1);
        let drifted_path = write_temp("aud-d.wav", &mono_wav(8000, &drifted));
        let strict = audio_compare(
            left.to_string_lossy().to_string(),
            drifted_path.to_string_lossy().to_string(),
            None,
        )
        .expect("strict compare");
        assert!(!strict.identical);
        assert!(strict.first_diff_at.is_some());
        let relaxed = audio_compare(
            left.to_string_lossy().to_string(),
            drifted_path.to_string_lossy().to_string(),
            Some(0.001),
        )
        .expect("relaxed compare");
        assert!(relaxed.identical);
    }

    #[test]
    fn audio_config_mismatch_is_honest() {
        let left = write_temp("aud-8k.wav", &mono_wav(8000, &[0, 1, 2, 3]));
        let right = write_temp("aud-16k.wav", &mono_wav(16000, &[0, 1, 2, 3]));
        let summary = audio_compare(
            left.to_string_lossy().to_string(),
            right.to_string_lossy().to_string(),
            None,
        )
        .expect("mismatch compare");
        assert!(summary.config_mismatch);
        assert!(!summary.identical);
        assert_eq!(summary.windows_total, 0);
        assert_eq!(summary.first_diff_at, None);
    }

    #[test]
    fn audio_tag_diff_detects_id3_differences() {
        let make_id3 = |title: &[u8], artist: &[u8]| -> Vec<u8> {
            let mut buf = vec![0u8; 256];
            let tail = &mut buf[128..256];
            tail[0..3].copy_from_slice(b"TAG");
            tail[3..3 + title.len()].copy_from_slice(title);
            tail[33..33 + artist.len()].copy_from_slice(artist);
            buf
        };
        let l = make_id3(b"Track One", b"Artist A");
        let r = make_id3(b"Track One", b"Artist B");
        let diffs = extract_audio_tag_diffs(&l, &r);
        assert!(
            diffs
                .iter()
                .any(|d| d.field == "Artist" && d.status == "different")
        );
        assert!(
            diffs
                .iter()
                .any(|d| d.field == "Title" && d.status == "same")
        );
    }

    #[test]
    fn parity_fixture_smoke_png_and_mp3() {
        let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tools/parity-harness/fixtures");
        let pic_l = fixtures.join("pic_heatmap_left.png");
        let pic_r = fixtures.join("pic_heatmap_right.png");
        if !pic_l.exists() || !pic_r.exists() {
            return;
        }
        let pic = picture_compare(
            pic_l.to_string_lossy().to_string(),
            pic_r.to_string_lossy().to_string(),
            None,
        )
        .expect("real parity PNG compare must succeed");
        assert!(!pic.identical);
        assert_eq!(pic.pixel_decoded, Some(true));
        assert_eq!(pic.differing_pixels, Some(64));
        assert_eq!(pic.total_pixels, Some(1024));
        assert_eq!(pic.bbox, Some([10, 10, 17, 17]));
        assert!(
            pic.heatmap_png_base64
                .as_ref()
                .is_some_and(|b| b.len() > 20)
        );

        let mp3_l = fixtures.join("aud_tags_left.mp3");
        let mp3_r = fixtures.join("aud_tags_right.mp3");
        let aud = audio_compare(
            mp3_l.to_string_lossy().to_string(),
            mp3_r.to_string_lossy().to_string(),
            None,
        )
        .expect("real parity MP3 compare must succeed");
        assert!(!aud.identical);
        assert!(!aud.config_mismatch);
        assert_eq!(aud.audio_format.as_deref(), Some("MP3"));
        assert_eq!(aud.sample_rate_l, 44100);
        assert!(
            aud.tag_diffs
                .iter()
                .any(|t| t.field == "Title" && t.status == "different")
        );
        assert!(
            aud.tag_diffs
                .iter()
                .any(|t| t.field == "Album" && t.status == "different")
        );
        assert!(
            aud.tag_diffs
                .iter()
                .any(|t| t.field == "Artist" && t.status == "same")
        );
    }
}
