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

/// Wire DTO returned by [`format_save_config`] after persisting `autocompare.formats.toml`
/// and hot-reloading the active [`FormatPluginRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatSaveConfigDto {
    pub config_path: String,
    pub rules_saved: usize,
    pub formats: Vec<FormatDescriptorDto>,
    pub warnings: Vec<String>,
}

/// Wire DTO returned by [`format_load_config`] after reading external `autocompare.formats.toml`
/// from disk and hot-reloading the active [`FormatPluginRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatLoadConfigDto {
    pub config_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    pub exists: bool,
    pub toml: String,
    pub formats: Vec<FormatDescriptorDto>,
    pub warnings: Vec<String>,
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

pub(crate) fn save_format_config_in(
    state: &AppState,
    toml: &str,
) -> Result<FormatSaveConfigDto, String> {
    let (rules_saved, reloaded, warnings) = state.save_and_reload_formats_toml(toml)?;
    Ok(FormatSaveConfigDto {
        config_path: state.format_config_path().display().to_string(),
        rules_saved,
        formats: list_formats_in(&reloaded),
        warnings,
    })
}

pub(crate) fn load_format_config_in(state: &AppState) -> FormatLoadConfigDto {
    let (source_path, toml, reloaded, warnings) = state.load_and_reload_formats_toml();
    let exists = source_path.is_some();
    FormatLoadConfigDto {
        config_path: state.format_config_path().display().to_string(),
        source_path: source_path.map(|p| p.display().to_string()),
        exists,
        toml,
        formats: list_formats_in(&reloaded),
        warnings,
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
    let formats = state.formats();
    list_formats_in(&formats)
}

/// Runs the matching [`autocompare_format_api::FormatConverterPlugin`] on `content` for `path`.
#[tauri::command]
pub fn format_convert(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<FormatConvertDto, String> {
    let formats = state.formats();
    convert_format_in(&formats, &path, &content)
}

/// Validates and writes `toml` to the app config `autocompare.formats.toml`, then hot-reloads
/// the active [`FormatPluginRegistry`] in [`AppState`].
#[tauri::command]
pub fn format_save_config(
    state: State<'_, AppState>,
    toml: String,
) -> Result<FormatSaveConfigDto, String> {
    save_format_config_in(&state, &toml)
}

/// Reads the highest-precedence external `autocompare.formats.toml` from disk and hot-reloads
/// [`AppState`] so external edits sync into `V2FileFormatsModal` on open.
#[tauri::command]
pub fn format_load_config(state: State<'_, AppState>) -> FormatLoadConfigDto {
    load_format_config_in(&state)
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
    use autocompare_store_api::MemoryStore;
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

    #[test]
    fn save_format_config_writes_toml_and_hot_reloads_app_state() {
        let dir =
            std::env::temp_dir().join(format!("autocompare-vfs-fmt-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let state = AppState::with_store_and_data_dir(Box::new(MemoryStore::new()), &dir);
        let toml = r#"
[[format]]
name = "Clean Env"
extensions = ["env"]
kind = "normalize_eol"
strip_trailing_whitespace = true
"#;
        let saved = save_format_config_in(&state, toml).expect("save_format_config_in");
        assert_eq!(saved.rules_saved, 1);
        assert!(saved.formats.iter().any(|f| f.extensions == vec!["env"]));
        assert!(state.format_config_path().is_file());

        let active = state.formats();
        let res = convert_format_in(&active, "zip:///bundle.zip#.prod.env", "KEY=1   \r\n")
            .expect("convert env");
        assert!(res.converted);
        assert_eq!(res.content, "KEY=1\n");

        // External edit on disk is picked up and hot-reloaded by load_format_config_in
        let external_toml = r#"
[[format]]
name = "External Properties"
extensions = ["properties"]
kind = "normalize_eol"
strip_trailing_whitespace = true
"#;
        std::fs::write(state.format_config_path(), external_toml).expect("external write");
        let loaded = load_format_config_in(&state);
        assert!(loaded.exists);
        assert!(loaded.toml.contains("External Properties"));
        assert!(
            loaded
                .formats
                .iter()
                .any(|f| f.extensions == vec!["properties"])
        );
        let reloaded_active = state.formats();
        let prop_res = convert_format_in(&reloaded_active, "app.properties", "a=1   \r\n")
            .expect("convert properties");
        assert!(prop_res.converted);
        assert_eq!(prop_res.content, "a=1\n");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
