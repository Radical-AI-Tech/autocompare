//! IPC commands exposing the compile-time [`ComparatorRegistry`] (`comparator_list`, `comparator_run`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use autocompare_comparator_api::{
    ComparatorDescriptor, ComparatorRegistry, CompareRequest, CompareSummary, CompareVerdict,
};
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// Serializable DTO for a registered [`ComparatorDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparatorDescriptorDto {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub extensions: Vec<String>,
    pub priority: i32,
    pub capabilities: Vec<String>,
}

impl From<ComparatorDescriptor> for ComparatorDescriptorDto {
    fn from(d: ComparatorDescriptor) -> Self {
        Self {
            id: d.id,
            title: d.title,
            subtitle: d.subtitle,
            extensions: d.extensions,
            priority: d.priority,
            capabilities: d
                .capabilities
                .into_iter()
                .map(|c| c.as_str().to_string())
                .collect(),
        }
    }
}

/// Serializable DTO for a [`CompareSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSummaryDto {
    pub comparator_id: String,
    pub verdict: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub left_count: u64,
    pub right_count: u64,
    pub diff_count: u64,
    pub details: BTreeMap<String, String>,
}

impl From<CompareSummary> for CompareSummaryDto {
    fn from(s: CompareSummary) -> Self {
        let verdict_str = s.verdict.as_str().to_string();
        let reason = match s.verdict {
            CompareVerdict::Incomparable { reason } => Some(reason),
            _ => None,
        };
        Self {
            comparator_id: s.comparator_id,
            verdict: verdict_str,
            reason,
            left_count: s.left_count,
            right_count: s.right_count,
            diff_count: s.diff_count,
            details: s.details,
        }
    }
}

/// Pure helper listing descriptors from any [`ComparatorRegistry`].
#[must_use]
pub fn comparator_list_with_registry(reg: &ComparatorRegistry) -> Vec<ComparatorDescriptorDto> {
    reg.descriptors().into_iter().map(Into::into).collect()
}

/// Pure helper executing a comparison through `reg`.
///
/// # Errors
///
/// Returns a human-readable error string if the comparator is unknown or comparison fails.
pub fn comparator_run_with_registry(
    reg: &ComparatorRegistry,
    comparator_id: Option<&str>,
    left_path: String,
    right_path: String,
    base_path: Option<String>,
    options: Option<BTreeMap<String, String>>,
) -> Result<CompareSummaryDto, String> {
    let req = CompareRequest {
        left_path,
        right_path,
        base_path,
        options: options.unwrap_or_default(),
    };
    let summary = match comparator_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => reg.compare_by_id(id, &req),
        None => reg.compare_auto(&req),
    }
    .map_err(|e| e.to_string())?;
    Ok(summary.into())
}

/// Lists all [`ComparatorPlugin`] descriptors registered on [`AppState`].
#[tauri::command]
pub fn comparator_list(state: tauri::State<'_, AppState>) -> Vec<ComparatorDescriptorDto> {
    comparator_list_with_registry(state.comparators())
}

/// Runs a registered [`ComparatorPlugin`] by explicit `comparator_id` or path auto-inference.
#[tauri::command]
pub fn comparator_run(
    state: tauri::State<'_, AppState>,
    comparator_id: Option<String>,
    left_path: String,
    right_path: String,
    base_path: Option<String>,
    options: Option<BTreeMap<String, String>>,
) -> Result<CompareSummaryDto, String> {
    comparator_run_with_registry(
        state.comparators(),
        comparator_id.as_deref(),
        left_path,
        right_path,
        base_path,
        options,
    )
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
    use autocompare_compare::default_comparator_registry;

    #[test]
    fn lists_and_dispatches_registered_comparators() {
        let reg = default_comparator_registry();
        let list = comparator_list_with_registry(&reg);
        assert_eq!(list.len(), 6);
        assert!(list.iter().any(|d| d.id == "table"));

        let stamp = std::process::id();
        let l = std::env::temp_dir().join(format!("cmp-cmd-l-{stamp}.txt"));
        let r = std::env::temp_dir().join(format!("cmp-cmd-r-{stamp}.txt"));
        std::fs::write(&l, "one\ntwo\n").expect("write l");
        std::fs::write(&r, "one\nthree\n").expect("write r");

        let summary = comparator_run_with_registry(
            &reg,
            None,
            l.to_string_lossy().to_string(),
            r.to_string_lossy().to_string(),
            None,
            None,
        )
        .expect("run auto");
        assert_eq!(summary.comparator_id, "text");
        assert_eq!(summary.verdict, "different");
        assert_eq!(summary.diff_count, 2);

        let _ = std::fs::remove_file(&l);
        let _ = std::fs::remove_file(&r);
    }
}
