//! Tauri IPC commands exposing injected [`VfsPluginRegistry`] and [`FormatPluginRegistry`] sockets.

#![forbid(unsafe_code)]

use autocompare_format_api::{FormatDescriptor, FormatPluginRegistry};
use autocompare_vfs_api::{VfsPluginRegistry, VfsProviderDescriptor};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::AppState;

/// Wire DTO describing a registered [`autocompare_vfs_api::VfsPlugin`] URI provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VfsProviderDto {
    pub id: String,
    pub title: String,
    pub schemes: Vec<String>,
    pub extensions: Vec<String>,
    pub read_only: bool,
    pub priority: i32,
}

impl From<VfsProviderDescriptor> for VfsProviderDto {
    fn from(d: VfsProviderDescriptor) -> Self {
        Self {
            id: d.id,
            title: d.title,
            schemes: d.schemes,
            extensions: d.extensions,
            read_only: d.read_only,
            priority: d.priority,
        }
    }
}

/// Wire DTO describing a registered [`autocompare_format_api::FormatConverterPlugin`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatDescriptorDto {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grammar_preset: Option<String>,
    pub read_only: bool,
    pub priority: i32,
}

impl From<FormatDescriptor> for FormatDescriptorDto {
    fn from(d: FormatDescriptor) -> Self {
        Self {
            id: d.id,
            name: d.name,
            extensions: d.extensions,
            kind: d.kind.as_str().to_string(),
            grammar_preset: d.grammar_preset,
            read_only: d.read_only,
            priority: d.priority,
        }
    }
}

/// Wire DTO returned by [`format_convert`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatConvertDto {
    pub converted: bool,
    pub content: String,
}

pub(crate) fn list_vfs_providers_in(reg: &VfsPluginRegistry) -> Vec<VfsProviderDto> {
    reg.descriptors()
        .into_iter()
        .map(VfsProviderDto::from)
        .collect()
}

pub(crate) fn list_formats_in(reg: &FormatPluginRegistry) -> Vec<FormatDescriptorDto> {
    reg.descriptors()
        .into_iter()
        .map(FormatDescriptorDto::from)
        .collect()
}

pub(crate) fn convert_format_in(
    reg: &FormatPluginRegistry,
    path: &str,
    content: &str,
) -> Result<FormatConvertDto, String> {
    match reg.convert(path, content.as_bytes()) {
        Ok(Some(bytes)) => Ok(FormatConvertDto {
            converted: true,
            content: String::from_utf8_lossy(&bytes).into_owned(),
        }),
        Ok(None) => Ok(FormatConvertDto {
            converted: false,
            content: content.to_string(),
        }),
        Err(err) => Err(err.to_string()),
    }
}

/// Lists all URI schemes registered in the active [`VfsPluginRegistry`].
#[tauri::command]
pub fn vfs_schemes(state: State<'_, AppState>) -> Vec<String> {
    state.vfs().schemes()
}

/// Lists all [`VfsProviderDto`] records registered in the active [`VfsPluginRegistry`].
#[tauri::command]
pub fn vfs_providers(state: State<'_, AppState>) -> Vec<VfsProviderDto> {
    list_vfs_providers_in(state.vfs())
}

/// Lists all [`FormatDescriptorDto`] records registered in the active [`FormatPluginRegistry`].
#[tauri::command]
pub fn format_list(state: State<'_, AppState>) -> Vec<FormatDescriptorDto> {
    list_formats_in(state.formats())
}

/// Runs the matching [`autocompare_format_api::FormatConverterPlugin`] on `content` for `path`.
#[tauri::command]
pub fn format_convert(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<FormatConvertDto, String> {
    convert_format_in(state.formats(), &path, &content)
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
    use autocompare_compare::default_format_plugin_registry;
    use autocompare_vfs::default_vfs_plugin_registry;

    #[test]
    fn lists_vfs_providers_and_converts_json_through_plugin_registry() {
        let vfs_reg = default_vfs_plugin_registry();
        let providers = list_vfs_providers_in(&vfs_reg);
        assert_eq!(providers.len(), 4);
        assert!(providers.iter().any(|p| p.id == "zip" && p.read_only));

        let fmt_reg = default_format_plugin_registry();
        let formats = list_formats_in(&fmt_reg);
        assert_eq!(formats.len(), 1);
        assert_eq!(formats[0].grammar_preset.as_deref(), Some("json"));

        let converted =
            convert_format_in(&fmt_reg, "config.json", r#"{"b":1,"a":2}"#).expect("convert json");
        assert!(converted.converted);
        assert!(converted.content.contains("\"a\": 2"));

        let passthrough = convert_format_in(&fmt_reg, "notes.txt", "raw").expect("passthrough");
        assert!(!passthrough.converted);
        assert_eq!(passthrough.content, "raw");
    }
}
