//! IPC commands exposing the compile-time [`GrammarRegistry`] (`grammar_list`,
//! `grammar_resolve`, `grammar_highlight_line`).

#![forbid(unsafe_code)]

use autocompare_grammar_api::{CommentSyntax, GrammarDescriptor, GrammarRegistry, GrammarSpan};
use autocompare_sessions::{GrammarPreset, load_settings_in};
use autocompare_store_api::StorageBackend;
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// Serializable DTO for a [`CommentSyntax`] rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentSyntaxDto {
    pub line_prefix: Option<String>,
    pub block_start: Option<String>,
    pub block_end: Option<String>,
    pub nested_blocks: bool,
}

impl From<CommentSyntax> for CommentSyntaxDto {
    fn from(c: CommentSyntax) -> Self {
        Self {
            line_prefix: c.line_prefix,
            block_start: c.block_start,
            block_end: c.block_end,
            nested_blocks: c.nested_blocks,
        }
    }
}

/// Serializable DTO for a registered [`GrammarDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrammarDescriptorDto {
    pub id: String,
    pub title: String,
    pub extensions: Vec<String>,
    pub syntax_family: String,
    pub ui_highlight_lang: String,
    pub comments: Vec<CommentSyntaxDto>,
    pub keywords: Vec<String>,
    pub ignore_case: bool,
    pub priority: i32,
}

impl From<GrammarDescriptor> for GrammarDescriptorDto {
    fn from(d: GrammarDescriptor) -> Self {
        let family_str = d.syntax_family.as_str().to_string();
        let ui_lang = d.syntax_family.ui_highlight_lang().to_string();
        Self {
            id: d.id,
            title: d.title,
            extensions: d.extensions,
            syntax_family: family_str,
            ui_highlight_lang: ui_lang,
            comments: d.comments.into_iter().map(Into::into).collect(),
            keywords: d.keywords,
            ignore_case: d.ignore_case,
            priority: d.priority,
        }
    }
}

/// Serializable DTO for a [`GrammarSpan`] token range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrammarSpanDto {
    pub start: usize,
    pub end: usize,
    pub kind: String,
}

impl From<GrammarSpan> for GrammarSpanDto {
    fn from(s: GrammarSpan) -> Self {
        Self {
            start: s.start,
            end: s.end,
            kind: s.kind.as_str().to_string(),
        }
    }
}

/// Merges any user-customized [`AppSettings::grammar_presets`] stored in `store`
/// onto the injected [`GrammarRegistry`].
#[must_use]
pub fn effective_grammar_registry(
    base: &GrammarRegistry,
    store: &dyn StorageBackend,
) -> GrammarRegistry {
    let mut reg = base.clone();
    if let Ok(settings) = load_settings_in(store) {
        for preset in &settings.grammar_presets {
            let matches_existing = reg
                .descriptor_by_id(&preset.name)
                .is_some_and(|existing| &GrammarPreset::from_descriptor(existing) == preset);
            if !matches_existing {
                let _ = reg.register(preset.into_plugin());
            }
        }
    }
    reg
}

/// Pure helper listing all effective [`GrammarDescriptorDto`]s.
#[must_use]
pub fn grammar_list_with_registry(reg: &GrammarRegistry) -> Vec<GrammarDescriptorDto> {
    reg.descriptors().into_iter().map(Into::into).collect()
}

/// Pure helper resolving a grammar by explicit `preset_name` or `path` extension,
/// falling back to `"default"` if registered.
#[must_use]
pub fn grammar_resolve_with_registry(
    reg: &GrammarRegistry,
    path: Option<&str>,
    preset_name: Option<&str>,
) -> Option<GrammarDescriptorDto> {
    if let Some(id) = preset_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
        && let Some(plugin) = reg.get(id)
    {
        return Some(plugin.descriptor().into());
    }
    if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty())
        && let Some(desc) = reg.resolve_for_path(p)
    {
        return Some(desc.into());
    }
    reg.get("default").map(|p| p.descriptor().into())
}

/// Pure helper highlighting `line` via explicit `preset_name` or `path` extension.
#[must_use]
pub fn grammar_highlight_with_registry(
    reg: &GrammarRegistry,
    line: &str,
    path: Option<&str>,
    preset_name: Option<&str>,
) -> Vec<GrammarSpanDto> {
    let plugin_opt = preset_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
        .and_then(|id| reg.get(id))
        .or_else(|| path.and_then(|p| reg.plugin_for_path(p)))
        .or_else(|| reg.get("default"));

    match plugin_opt {
        Some(plugin) => plugin
            .highlight_line(line)
            .into_iter()
            .map(Into::into)
            .collect(),
        None => Vec::new(),
    }
}

/// Lists all [`GrammarPlugin`] presets (built-in + user settings overrides).
#[tauri::command]
pub fn grammar_list(state: tauri::State<'_, AppState>) -> Vec<GrammarDescriptorDto> {
    let reg = effective_grammar_registry(state.grammars(), state.store());
    grammar_list_with_registry(&reg)
}

/// Resolves a [`GrammarDescriptorDto`] from `preset_name` or `path`.
#[tauri::command]
#[allow(non_snake_case)]
pub fn grammar_resolve(
    state: tauri::State<'_, AppState>,
    path: Option<String>,
    presetName: Option<String>,
    preset_name: Option<String>,
) -> Option<GrammarDescriptorDto> {
    let reg = effective_grammar_registry(state.grammars(), state.store());
    let chosen = presetName.or(preset_name);
    grammar_resolve_with_registry(&reg, path.as_deref(), chosen.as_deref())
}

/// Tokenizes `line` into syntax highlight spans using the resolved [`GrammarPlugin`].
#[tauri::command]
#[allow(non_snake_case)]
pub fn grammar_highlight_line(
    state: tauri::State<'_, AppState>,
    line: String,
    path: Option<String>,
    presetName: Option<String>,
    preset_name: Option<String>,
) -> Vec<GrammarSpanDto> {
    let reg = effective_grammar_registry(state.grammars(), state.store());
    let chosen = presetName.or(preset_name);
    grammar_highlight_with_registry(&reg, &line, path.as_deref(), chosen.as_deref())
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
    use autocompare_diff::default_grammar_registry;
    use autocompare_sessions::{AppSettings, save_settings_in};
    use autocompare_store_api::MemoryStore;

    #[test]
    fn lists_merges_user_settings_presets_and_highlights_lines() {
        let store = MemoryStore::new();
        let mut settings = AppSettings::new();
        settings.add_grammar_preset(
            GrammarPreset::new("lua")
                .with_extensions(vec!["lua".to_string()])
                .with_line_comment("--")
                .with_block_comment("--[[", "]]"),
        );
        save_settings_in(&store, &settings).expect("save settings");

        let base = default_grammar_registry();
        let reg = effective_grammar_registry(&base, &store);
        let all = grammar_list_with_registry(&reg);
        assert!(all.iter().any(|d| d.id == "lua"));

        let lua = grammar_resolve_with_registry(&reg, Some("/scripts/init.lua"), None)
            .expect("resolve lua");
        assert_eq!(lua.id, "lua");
        assert_eq!(lua.comments[0].line_prefix.as_deref(), Some("--"));

        let spans =
            grammar_highlight_with_registry(&reg, "pub fn main() { // hi }", Some("a.rs"), None);
        assert!(spans.iter().any(|s| s.kind == "keyword"));
        assert!(spans.iter().any(|s| s.kind == "comment"));
    }
}
