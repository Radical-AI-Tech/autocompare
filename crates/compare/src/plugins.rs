//! Built-in [`ComparatorPlugin`] implementations wrapping `autocompare-compare` engines.
//!
//! Exposes stateless adapters for `text`, `folder`, `table`, `hex`, `picture`, and `audio`
//! along with [`default_comparator_registry`] so `L3` host shells (`src-tauri`,
//! `autocompare-server`, `autocompare-cli`) can wire all built-in diff engines in one line
//! while letting external crates register additional [`ComparatorPlugin`] trait objects.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::Path;

use autocompare_comparator_api::{
    ComparatorCapability, ComparatorDescriptor, ComparatorError, ComparatorPlugin,
    ComparatorRegistry, CompareRequest, CompareSummary, CompareVerdict, Result as ComparatorResult,
};
use autocompare_diff::Op;

use crate::{
    Error, FolderOptions, FolderStatus, PictureOptions, TableOptions, TextOptions,
    compare_audio_files_with_tolerance, compare_binary_files, compare_folders,
    compare_picture_files, compare_table_files, compare_text_files, media::AudioTolerance,
};

fn map_compare_error(err: Error) -> ComparatorError {
    match err {
        Error::Missing { path } => ComparatorError::Missing(path),
        Error::Io { path, source } => {
            ComparatorError::Io(format!("reading {path} failed: {source}"))
        }
        Error::Unsupported { path, what } => {
            ComparatorError::Unsupported(format!("{path}: {what}"))
        }
        Error::Cancelled => ComparatorError::Cancelled,
    }
}

/// Built-in line-by-line text [`ComparatorPlugin`] (`id = "text"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct TextComparatorPlugin;

impl ComparatorPlugin for TextComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "text",
            "Text Compare",
            "Line-by-line text comparison with case and whitespace rules",
        )
        .with_priority(10)
        .with_capabilities([
            ComparatorCapability::TwoWay,
            ComparatorCapability::PagedRows,
            ComparatorCapability::InlineEdit,
        ])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let opts = TextOptions {
            ignore_case: req.bool_option("ignore_case", false),
            ignore_space_change: req.bool_option("ignore_space_change", false),
            minor_unimportant: req.bool_option("minor_unimportant", false),
            ..Default::default()
        };
        let cmp = compare_text_files(Path::new(&req.left_path), Path::new(&req.right_path), &opts)
            .map_err(map_compare_error)?;
        let diff_ops = cmp
            .script
            .ops
            .iter()
            .filter(|op| !matches!(op, Op::Equal { .. }))
            .count() as u64;
        let verdict = if diff_ops == 0 {
            CompareVerdict::Identical
        } else {
            CompareVerdict::Different
        };
        Ok(CompareSummary {
            comparator_id: "text".to_string(),
            verdict,
            left_count: cmp.left_lines.len() as u64,
            right_count: cmp.right_lines.len() as u64,
            diff_count: diff_ops,
            details: BTreeMap::new(),
        })
    }
}

/// Built-in recursive directory tree [`ComparatorPlugin`] (`id = "folder"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct FolderComparatorPlugin;

impl ComparatorPlugin for FolderComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "folder",
            "Folder Compare",
            "Recursive directory hierarchy comparison",
        )
        .with_priority(10)
        .with_capabilities([
            ComparatorCapability::TwoWay,
            ComparatorCapability::DirectoryTree,
        ])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let depth_limit = req
            .options
            .get("depth_limit")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(32);
        let opts = FolderOptions {
            content_compare: req.bool_option("content_compare", false),
            case_insensitive: req.bool_option("case_insensitive", false),
            depth_limit,
            include: req.options.get("include").cloned(),
            exclude: req.options.get("exclude").cloned(),
            masks: req.options.get("masks").cloned(),
        };
        let cmp = compare_folders(Path::new(&req.left_path), Path::new(&req.right_path), &opts)
            .map_err(map_compare_error)?;
        let left_count = cmp.entries.iter().filter(|e| e.left.is_some()).count() as u64;
        let right_count = cmp.entries.iter().filter(|e| e.right.is_some()).count() as u64;
        let diff_count = cmp
            .entries
            .iter()
            .filter(|e| e.status != FolderStatus::Same)
            .count() as u64;
        let mut details = BTreeMap::new();
        details.insert("truncated".to_string(), cmp.truncated.to_string());
        details.insert("total_entries".to_string(), cmp.entries.len().to_string());
        Ok(CompareSummary {
            comparator_id: "folder".to_string(),
            verdict: if diff_count == 0 {
                CompareVerdict::Identical
            } else {
                CompareVerdict::Different
            },
            left_count,
            right_count,
            diff_count,
            details,
        })
    }
}

/// Built-in delimited CSV/TSV table [`ComparatorPlugin`] (`id = "table"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct TableComparatorPlugin;

impl ComparatorPlugin for TableComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "table",
            "Table Compare",
            "Cell-by-cell CSV and TSV tabular comparison",
        )
        .with_extensions([".csv", ".tsv"])
        .with_priority(20)
        .with_capabilities([
            ComparatorCapability::TwoWay,
            ComparatorCapability::PagedRows,
            ComparatorCapability::InlineEdit,
        ])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let inferred_delim = if req.left_path.to_ascii_lowercase().ends_with(".tsv") {
            '\t'
        } else {
            ','
        };
        let delimiter = req
            .options
            .get("delimiter")
            .and_then(|s| s.chars().next())
            .unwrap_or(inferred_delim);
        let header = req.bool_option("header", true);
        let opts = TableOptions { delimiter, header };
        let cmp = compare_table_files(Path::new(&req.left_path), Path::new(&req.right_path), &opts)
            .map_err(map_compare_error)?;
        let diff_ops = cmp
            .script
            .ops
            .iter()
            .filter(|op| !matches!(op, Op::Equal { .. }))
            .count() as u64;
        let mut details = BTreeMap::new();
        details.insert("left_columns".to_string(), cmp.header_l.len().to_string());
        details.insert("right_columns".to_string(), cmp.header_r.len().to_string());
        Ok(CompareSummary {
            comparator_id: "table".to_string(),
            verdict: if diff_ops == 0 && cmp.header_l == cmp.header_r {
                CompareVerdict::Identical
            } else {
                CompareVerdict::Different
            },
            left_count: cmp.rows_l.len() as u64,
            right_count: cmp.rows_r.len() as u64,
            diff_count: diff_ops,
            details,
        })
    }
}

/// Built-in byte-level binary/hex [`ComparatorPlugin`] (`id = "hex"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct HexComparatorPlugin;

impl ComparatorPlugin for HexComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "hex",
            "Hex Compare",
            "Byte-by-byte binary file inspection and diffing",
        )
        .with_extensions([".bin", ".exe", ".dll", ".so", ".dylib", ".wasm", ".o"])
        .with_priority(15)
        .with_capabilities([
            ComparatorCapability::TwoWay,
            ComparatorCapability::PagedRows,
            ComparatorCapability::InlineEdit,
        ])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let max_hunks = req
            .options
            .get("max_hunks")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(256);
        let cmp = compare_binary_files(
            Path::new(&req.left_path),
            Path::new(&req.right_path),
            max_hunks,
        )
        .map_err(map_compare_error)?;
        let identical = cmp.first_diff.is_none() && cmp.left_size == cmp.right_size;
        let mut details = BTreeMap::new();
        details.insert("truncated".to_string(), cmp.truncated.to_string());
        if let Some(off) = cmp.first_diff {
            details.insert("first_diff_offset".to_string(), off.to_string());
        }
        Ok(CompareSummary {
            comparator_id: "hex".to_string(),
            verdict: if identical {
                CompareVerdict::Identical
            } else {
                CompareVerdict::Different
            },
            left_count: cmp.left_size,
            right_count: cmp.right_size,
            diff_count: cmp.hunks.len() as u64,
            details,
        })
    }
}

/// Built-in pixel-wise image [`ComparatorPlugin`] (`id = "picture"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct PictureComparatorPlugin;

impl ComparatorPlugin for PictureComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "picture",
            "Picture Compare",
            "Pixel-by-pixel PNG, BMP, and PPM comparison",
        )
        .with_extensions([".png", ".bmp", ".ppm"])
        .with_priority(30)
        .with_capabilities([ComparatorCapability::TwoWay, ComparatorCapability::ReadOnly])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let cmp = compare_picture_files(
            Path::new(&req.left_path),
            Path::new(&req.right_path),
            &PictureOptions::default(),
        )
        .map_err(map_compare_error)?;
        let left_px = u64::from(cmp.diff.width_l).saturating_mul(u64::from(cmp.diff.height_l));
        let right_px = u64::from(cmp.diff.width_r).saturating_mul(u64::from(cmp.diff.height_r));
        let mut details = BTreeMap::new();
        details.insert(
            "left_dimensions".to_string(),
            format!("{}x{}", cmp.diff.width_l, cmp.diff.height_l),
        );
        details.insert(
            "right_dimensions".to_string(),
            format!("{}x{}", cmp.diff.width_r, cmp.diff.height_r),
        );
        Ok(CompareSummary {
            comparator_id: "picture".to_string(),
            verdict: if cmp.diff.identical {
                CompareVerdict::Identical
            } else {
                CompareVerdict::Different
            },
            left_count: left_px,
            right_count: right_px,
            diff_count: cmp.diff.differing,
            details,
        })
    }
}

/// Built-in PCM audio [`ComparatorPlugin`] (`id = "audio"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AudioComparatorPlugin;

impl ComparatorPlugin for AudioComparatorPlugin {
    fn descriptor(&self) -> ComparatorDescriptor {
        ComparatorDescriptor::new(
            "audio",
            "Audio Compare",
            "Sample-level WAV and MP3 waveform comparison",
        )
        .with_extensions([".wav", ".mp3"])
        .with_priority(30)
        .with_capabilities([ComparatorCapability::TwoWay, ComparatorCapability::ReadOnly])
    }

    fn compare(&self, req: &CompareRequest) -> ComparatorResult<CompareSummary> {
        let amplitude_tolerance = req
            .options
            .get("amplitude_tolerance")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.0);
        let cmp = compare_audio_files_with_tolerance(
            Path::new(&req.left_path),
            Path::new(&req.right_path),
            &AudioTolerance {
                amplitude_tolerance,
            },
        )
        .map_err(map_compare_error)?;

        let verdict = if cmp.diff.config_mismatch {
            CompareVerdict::Incomparable {
                reason: format!(
                    "audio config mismatch ({} Hz / {} ch vs {} Hz / {} ch)",
                    cmp.diff.sample_rate_l,
                    cmp.diff.channels_l,
                    cmp.diff.sample_rate_r,
                    cmp.diff.channels_r
                ),
            }
        } else if cmp.diff.identical {
            CompareVerdict::Identical
        } else {
            CompareVerdict::Different
        };

        let mut details = BTreeMap::new();
        details.insert(
            "sample_rate_left".to_string(),
            cmp.diff.sample_rate_l.to_string(),
        );
        details.insert(
            "sample_rate_right".to_string(),
            cmp.diff.sample_rate_r.to_string(),
        );
        Ok(CompareSummary {
            comparator_id: "audio".to_string(),
            verdict,
            left_count: cmp.diff.windows_total,
            right_count: cmp.diff.windows_total,
            diff_count: cmp.diff.windows_differing,
            details,
        })
    }
}

/// Returns boxed instances of all 6 built-in [`ComparatorPlugin`] engines.
#[must_use]
pub fn builtin_comparator_plugins() -> Vec<Box<dyn ComparatorPlugin>> {
    vec![
        Box::new(TextComparatorPlugin),
        Box::new(FolderComparatorPlugin),
        Box::new(TableComparatorPlugin),
        Box::new(HexComparatorPlugin),
        Box::new(PictureComparatorPlugin),
        Box::new(AudioComparatorPlugin),
    ]
}

/// Constructs a [`ComparatorRegistry`] pre-populated with all built-in [`ComparatorPlugin`] engines.
#[must_use]
pub fn default_comparator_registry() -> ComparatorRegistry {
    let mut reg = ComparatorRegistry::new();
    for plugin in builtin_comparator_plugins() {
        let _ = reg.register(plugin);
    }
    reg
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
    use tempfile::tempdir;

    #[test]
    fn default_registry_infers_and_executes_builtin_comparators() {
        let reg = default_comparator_registry();
        assert_eq!(reg.len(), 6);
        assert_eq!(reg.infer_for_paths(&["/tmp/data.csv"]), "table");
        assert_eq!(reg.infer_for_paths(&["/tmp/icon.png"]), "picture");
        assert_eq!(reg.infer_for_paths(&["/tmp/clip.wav"]), "audio");
        assert_eq!(reg.infer_for_paths(&["/tmp/module.wasm"]), "hex");
        assert_eq!(reg.infer_for_paths(&["/tmp/tree/"]), "folder");
        assert_eq!(reg.infer_for_paths(&["/tmp/notes.rs"]), "text");

        let dir = tempdir().expect("tempdir");
        let l_csv = dir.path().join("left.csv");
        let r_csv = dir.path().join("right.csv");
        std::fs::write(&l_csv, "id,val\n1,10\n").expect("write l_csv");
        std::fs::write(&r_csv, "id,val\n1,20\n").expect("write r_csv");

        let csv_summary = reg
            .compare_auto(&CompareRequest::two_way(
                l_csv.to_string_lossy(),
                r_csv.to_string_lossy(),
            ))
            .expect("table auto compare");
        assert_eq!(csv_summary.comparator_id, "table");
        assert_eq!(csv_summary.verdict, CompareVerdict::Different);
        assert_eq!(csv_summary.diff_count, 2);

        let same_summary = reg
            .compare_by_id(
                "text",
                &CompareRequest::two_way(l_csv.to_string_lossy(), l_csv.to_string_lossy()),
            )
            .expect("text compare same");
        assert_eq!(same_summary.verdict, CompareVerdict::Identical);
    }
}
