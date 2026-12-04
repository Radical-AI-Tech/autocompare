//! Session, settings, pluggable KV store, and report-export IPC commands.
//!
//! All session, settings, and preference persistence routes strictly through
//! the injected `&dyn autocompare_store_api::StorageBackend` trait object on
//! [`crate::state::AppState`] via [`autocompare_sessions`]. This module has
//! zero knowledge of concrete storage backends (`RedbStore`, `MemoryStore`,
//! OPFS, etc.). Report exports remain confined to the system temp directory.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use autocompare_sessions::{
    AppSettings, CURRENT_SESSION_SCHEMA_VERSION, CURRENT_SETTINGS_SCHEMA_VERSION, GrammarPreset,
    SessionDocument, SessionTab, StoredSessionEntry as SessionEntry,
};
use autocompare_sessions::{
    delete_session_in, kv_del_in, kv_get_in, kv_list_in, kv_put_in, list_sessions_in,
    load_session_in, load_settings_in, save_session_in, save_settings_in,
};
use autocompare_store_api::StorageBackend;

use crate::state::AppState;

/// Counter for minted session ids (process-unique, never reused).
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// Report formats accepted by [`report_export`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportFormat {
    Html,
    Json,
    Md,
    Patch,
    Csv,
}

impl ReportFormat {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "html" | "htm" => Ok(Self::Html),
            "json" => Ok(Self::Json),
            "md" | "markdown" => Ok(Self::Md),
            "patch" | "diff" => Ok(Self::Patch),
            "csv" => Ok(Self::Csv),
            _ => Err(format!(
                "unknown report format '{raw}'; expected html, json, md, patch, or csv"
            )),
        }
    }
}

/// Mint a process-unique session id.
fn mint_session_id() -> String {
    let counter = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("sess-{millis}-{counter}")
}

/// Atomic write (sibling `.tmp` file + rename) used for confined report files.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp: std::ffi::OsString = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp_path = PathBuf::from(tmp);
    if let Err(source) = std::fs::write(&tmp_path, bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("writing {} failed: {source}", path.display()));
    }
    if let Err(source) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("writing {} failed: {source}", path.display()));
    }
    Ok(())
}

/// Resolve `raw` to a path confined to the system temp directory:
/// relative paths resolve under it, absolute paths must already be
/// inside it. Anything else is an error.
fn confined_tmp_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("out_path must not be empty".to_string());
    }
    let base = std::env::temp_dir();
    let candidate = Path::new(raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    };
    if joined.starts_with(&base) {
        Ok(joined)
    } else {
        Err("out_path must stay under the system temp directory".to_string())
    }
}

/// Escape HTML special characters (`&`, `<`, `>`, `"`, `'`).
fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Validates a session descriptor prior to saving or exporting.
fn validate_descriptor(doc: &SessionDocument) -> Result<(), String> {
    if doc.schema_version > CURRENT_SESSION_SCHEMA_VERSION {
        return Err(format!(
            "unsupported session schema version {}",
            doc.schema_version
        ));
    }
    if !doc.tabs.is_empty() && doc.active_tab_index >= doc.tabs.len() {
        return Err("active_tab_index is out of range for the tab list".to_string());
    }
    for tab in &doc.tabs {
        if tab.id.is_empty() {
            return Err("session tab id must not be empty".to_string());
        }
    }
    Ok(())
}

/// Backend-agnostic implementation of [`session_list`].
pub fn session_list_with_store(store: &dyn StorageBackend) -> Vec<SessionEntry> {
    list_sessions_in(store)
}

/// Backend-agnostic implementation of [`session_load`].
pub fn session_load_with_store(
    store: &dyn StorageBackend,
    id: &str,
) -> Result<SessionDocument, String> {
    load_session_in(store, id).map_err(|e| e.to_string())
}

/// Backend-agnostic implementation of [`session_save`].
pub fn session_save_with_store(
    store: &dyn StorageBackend,
    descriptor: SessionDocument,
) -> Result<String, String> {
    validate_descriptor(&descriptor)?;
    if descriptor.locked {
        return Err("session is locked against overwrite".to_string());
    }
    let id = mint_session_id();
    save_session_in(store, &id, &descriptor).map_err(|e| e.to_string())?;
    Ok(id)
}

/// Backend-agnostic implementation of [`session_delete`].
pub fn session_delete_with_store(store: &dyn StorageBackend, id: &str) -> Result<bool, String> {
    delete_session_in(store, id).map_err(|e| e.to_string())
}

/// Backend-agnostic implementation of [`settings_get`].
pub fn settings_get_with_store(store: &dyn StorageBackend) -> Result<AppSettings, String> {
    load_settings_in(store).map_err(|e| e.to_string())
}

/// Backend-agnostic implementation of [`settings_set`].
pub fn settings_set_with_store(
    store: &dyn StorageBackend,
    patch: serde_json::Value,
) -> Result<AppSettings, String> {
    let fields = match patch {
        serde_json::Value::Object(fields) => fields,
        _ => return Err("settings patch must be a JSON object".to_string()),
    };
    let current = settings_get_with_store(store)?;
    if current.locked {
        return Err("settings are locked against modification".to_string());
    }
    let mut next = current;
    for (key, value) in &fields {
        apply_setting(&mut next, key, value)?;
    }
    save_settings_in(store, &next).map_err(|e| e.to_string())?;
    Ok(next)
}

/// Lists saved sessions in ascending id order through the active [`StorageBackend`].
#[tauri::command]
pub fn session_list(state: tauri::State<'_, AppState>) -> Vec<SessionEntry> {
    session_list_with_store(state.store())
}

/// Loads a saved session by id through the active [`StorageBackend`].
#[tauri::command]
pub fn session_load(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<SessionDocument, String> {
    session_load_with_store(state.store(), &id)
}

/// Saves a session descriptor under a minted id through the active [`StorageBackend`].
#[tauri::command]
pub fn session_save(
    state: tauri::State<'_, AppState>,
    descriptor: SessionDocument,
) -> Result<String, String> {
    session_save_with_store(state.store(), descriptor)
}

/// Deletes a saved session by id through the active [`StorageBackend`].
#[tauri::command]
pub fn session_delete(state: tauri::State<'_, AppState>, id: String) -> Result<bool, String> {
    session_delete_with_store(state.store(), &id)
}

/// Loads persisted settings (or defaults) through the active [`StorageBackend`].
#[tauri::command]
pub fn settings_get(state: tauri::State<'_, AppState>) -> Result<AppSettings, String> {
    settings_get_with_store(state.store())
}

/// Applies a validated JSON settings patch through the active [`StorageBackend`].
#[tauri::command]
pub fn settings_set(
    state: tauri::State<'_, AppState>,
    patch: serde_json::Value,
) -> Result<AppSettings, String> {
    settings_set_with_store(state.store(), patch)
}

/// Reads a scoped key-value entry (`scope`: `"ui_prefs"` or `"ephemeral"`) from [`StorageBackend`].
#[tauri::command]
pub fn store_get(
    state: tauri::State<'_, AppState>,
    scope: String,
    key: String,
) -> Result<Option<String>, String> {
    kv_get_in(state.store(), &scope, &key).map_err(|e| e.to_string())
}

/// Writes a scoped key-value entry (`scope`: `"ui_prefs"` or `"ephemeral"`) to [`StorageBackend`].
#[tauri::command]
pub fn store_put(
    state: tauri::State<'_, AppState>,
    scope: String,
    key: String,
    value: String,
) -> Result<(), String> {
    kv_put_in(state.store(), &scope, &key, &value).map_err(|e| e.to_string())
}

/// Deletes a scoped key-value entry (`scope`: `"ui_prefs"` or `"ephemeral"`) from [`StorageBackend`].
#[tauri::command]
pub fn store_del(
    state: tauri::State<'_, AppState>,
    scope: String,
    key: String,
) -> Result<(), String> {
    kv_del_in(state.store(), &scope, &key).map_err(|e| e.to_string())
}

/// Lists all keys in a scope (`"ui_prefs"` or `"ephemeral"`) from [`StorageBackend`].
#[tauri::command]
pub fn store_list(state: tauri::State<'_, AppState>, scope: String) -> Result<Vec<String>, String> {
    kv_list_in(state.store(), &scope).map_err(|e| e.to_string())
}

/// Applies one validated patch field. Unknown keys and mistyped values
/// are errors.
fn apply_setting(
    settings: &mut AppSettings,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), String> {
    let type_error = |expected: &str| format!("settings key '{key}' must be {expected}");
    match key {
        "theme" => {
            let text = value.as_str().ok_or_else(|| type_error("a string"))?;
            settings.theme = text.to_string();
        }
        "keymap" => {
            let text = value.as_str().ok_or_else(|| type_error("a string"))?;
            settings.keymap = text.to_string();
        }
        "grammar_preset_name" | "grammar_preset" | "grammar" => {
            let text = value.as_str().ok_or_else(|| type_error("a string"))?;
            settings.grammar_preset_name = text.to_string();
        }
        "grammar_presets" => {
            let presets: Vec<GrammarPreset> = serde_json::from_value(value.clone())
                .map_err(|_| type_error("an array of GrammarPreset objects"))?;
            if presets.iter().any(|p| p.name.trim().is_empty()) {
                return Err("grammar_presets entries must have a non-empty name".to_string());
            }
            settings.grammar_presets = presets;
        }
        "font_family" => {
            if value.is_null() {
                settings.font_family = None;
            } else {
                let text = value
                    .as_str()
                    .ok_or_else(|| type_error("a string or null"))?;
                settings.font_family = Some(text.to_string());
            }
        }
        "font_size" => {
            if value.is_null() {
                settings.font_size = None;
            } else {
                let num = value
                    .as_u64()
                    .ok_or_else(|| type_error("a number or null"))?;
                settings.font_size =
                    Some(u32::try_from(num).map_err(|_| type_error("a number or null"))?);
            }
        }
        "tab_size" => {
            if value.is_null() {
                settings.tab_size = None;
            } else {
                let num = value
                    .as_u64()
                    .ok_or_else(|| type_error("a number or null"))?;
                settings.tab_size =
                    Some(u32::try_from(num).map_err(|_| type_error("a number or null"))?);
            }
        }
        "auto_save" => {
            settings.auto_save = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
        }
        "show_line_numbers" => {
            settings.show_line_numbers = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
        }
        "locked" => {
            settings.locked = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
        }
        "extra" => {
            let fields = value.as_object().ok_or_else(|| type_error("an object"))?;
            let mut extra = HashMap::new();
            for (k, v) in fields {
                if let Some(text) = v.as_str() {
                    extra.insert(k.clone(), text.to_string());
                } else if let Some(num) = v.as_i64() {
                    extra.insert(k.clone(), num.to_string());
                } else if let Some(num) = v.as_u64() {
                    extra.insert(k.clone(), num.to_string());
                } else if let Some(flag) = v.as_bool() {
                    extra.insert(k.clone(), flag.to_string());
                } else {
                    return Err(format!("settings key 'extra.{k}' must be a scalar"));
                }
            }
            settings.extra = extra;
        }
        "schema_version" => {
            let version = value.as_u64().ok_or_else(|| type_error("a number"))?;
            if version != u64::from(CURRENT_SETTINGS_SCHEMA_VERSION) {
                return Err(format!("unsupported settings schema version {version}"));
            }
        }
        _ => {
            return Err(format!("unknown settings key: '{key}'"));
        }
    }
    Ok(())
}

/// Renders a session descriptor to `html`, `json`, `md`, `patch`, or `csv`
/// (or writes a pre-rendered diff report body when `rendered_body` is supplied)
/// and writes it to `out_path` (confined to the temp directory). Returns the
/// written path. The file is verified non-empty after the write.
#[tauri::command]
pub fn report_export(
    session: SessionDocument,
    format: String,
    out_path: String,
    rendered_body: Option<String>,
) -> Result<String, String> {
    validate_descriptor(&session)?;
    let parsed_format = ReportFormat::parse(&format)?;
    let rendered = match rendered_body {
        Some(body) if !body.trim().is_empty() => body,
        _ => match parsed_format {
            ReportFormat::Html => render_html_report(&session),
            ReportFormat::Json => serde_json::to_string_pretty(&session)
                .map_err(|source| format!("encoding report failed: {source}"))?,
            ReportFormat::Md => render_markdown_report(&session),
            ReportFormat::Patch => render_markdown_report(&session),
            ReportFormat::Csv => render_csv_report(&session),
        },
    };
    if rendered.is_empty() {
        return Err("rendered report is empty".to_string());
    }
    let path = confined_tmp_path(&out_path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|source| format!("creating {} failed: {source}", parent.display()))?;
    }
    atomic_write(&path, rendered.as_bytes())?;
    let non_empty = std::fs::metadata(&path)
        .map(|meta| meta.len() > 0)
        .unwrap_or(false);
    if !non_empty {
        return Err(format!("report at {} is empty", path.display()));
    }
    Ok(path.to_string_lossy().to_string())
}

/// Markdown report body for a session descriptor.
fn render_markdown_report(session: &SessionDocument) -> String {
    let title = session.name.as_deref().unwrap_or("Session report");
    let mut out = String::new();
    out.push_str("# ");
    out.push_str(title);
    out.push_str("\n\n");
    out.push_str(&format!("Tabs: {}\n\n", session.tabs.len()));
    for (index, tab) in session.tabs.iter().enumerate() {
        out.push_str(&format!(
            "## {}. {} (`{}`)\n\n",
            index + 1,
            tab.title,
            tab.session_type
        ));
        if let Some(left) = tab.left_path.as_deref() {
            out.push_str(&format!("- Left: `{left}`\n"));
        }
        if let Some(right) = tab.right_path.as_deref() {
            out.push_str(&format!("- Right: `{right}`\n"));
        }
        if let Some(base) = tab.base_path.as_deref() {
            out.push_str(&format!("- Base: `{base}`\n"));
        }
        out.push('\n');
    }
    out
}

/// HTML report body for a session descriptor. All interpolated text is
/// escaped.
fn render_html_report(session: &SessionDocument) -> String {
    let title = session.name.as_deref().unwrap_or("Session report");
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>");
    out.push_str(&escape_html(title));
    out.push_str("</title>\n</head>\n<body>\n<h1>");
    out.push_str(&escape_html(title));
    out.push_str("</h1>\n<ul>\n");
    for tab in &session.tabs {
        out.push_str("<li><strong>");
        out.push_str(&escape_html(&tab.title));
        out.push_str("</strong> (");
        out.push_str(&escape_html(&tab.session_type));
        out.push(')');
        if let Some(left) = tab.left_path.as_deref() {
            out.push_str(" left=");
            out.push_str(&escape_html(left));
        }
        if let Some(right) = tab.right_path.as_deref() {
            out.push_str(" right=");
            out.push_str(&escape_html(right));
        }
        out.push_str("</li>\n");
    }
    out.push_str("</ul>\n</body>\n</html>\n");
    out
}

/// CSV fallback report body for a session descriptor.
fn render_csv_report(session: &SessionDocument) -> String {
    let mut out = String::from("Title,Type,Left,Right\n");
    for tab in &session.tabs {
        let left = tab.left_path.as_deref().unwrap_or("").replace('"', "\"\"");
        let right = tab.right_path.as_deref().unwrap_or("").replace('"', "\"\"");
        let title = tab.title.replace('"', "\"\"");
        let kind = tab.session_type.replace('"', "\"\"");
        out.push_str(&format!("\"{title}\",\"{kind}\",\"{left}\",\"{right}\"\n"));
    }
    out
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
    use autocompare_store_api::MemoryStore;

    fn make_store() -> Box<dyn StorageBackend> {
        Box::new(MemoryStore::new())
    }

    fn sample_tab(id: &str) -> SessionTab {
        SessionTab {
            id: id.to_string(),
            title: format!("Tab {id}"),
            session_type: "text".to_string(),
            left_path: Some("/tmp/left.txt".to_string()),
            right_path: Some("/tmp/right.txt".to_string()),
            base_path: None,
            output_path: None,
            read_only: false,
            locked: false,
            options: HashMap::new(),
        }
    }

    fn sample_doc() -> SessionDocument {
        SessionDocument {
            schema_version: CURRENT_SESSION_SCHEMA_VERSION,
            tabs: vec![sample_tab("tab-1"), sample_tab("tab-2")],
            active_tab_index: 1,
            name: Some("wave-1d <report> & check".to_string()),
            locked: false,
        }
    }

    fn unique_path(name: &str) -> PathBuf {
        let n = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("wave1d-session-tests-{n}-{name}"))
    }

    #[test]
    fn descriptor_round_trip() {
        let doc = sample_doc();
        let json = serde_json::to_string(&doc).expect("serialize");
        assert!(json.contains("session_type"));
        assert!(json.contains("active_tab_index"));
        let back: SessionDocument = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(doc, back);
    }

    #[test]
    fn save_load_list_round_trip() {
        let store = make_store();
        let doc = sample_doc();
        let id = session_save_with_store(store.as_ref(), doc.clone()).expect("save");
        let loaded = session_load_with_store(store.as_ref(), &id).expect("load");
        assert_eq!(loaded.tabs, doc.tabs);
        assert_eq!(loaded.name, doc.name);
        let entries = session_list_with_store(store.as_ref());
        assert!(entries.iter().any(|e| e.id == id && e.tabs == 2));
    }

    #[test]
    fn load_missing_session_errors() {
        let store = make_store();
        let err = session_load_with_store(store.as_ref(), "sess-does-not-exist-1d")
            .expect_err("must fail");
        assert!(err.contains("not found"), "unexpected: {err}");
    }

    #[test]
    fn load_rejects_bad_ids() {
        let store = make_store();
        for bad in ["", "../evil", "a/b", "a\\b", "..", "."] {
            assert!(
                session_load_with_store(store.as_ref(), bad).is_err(),
                "id: {bad}"
            );
        }
    }

    #[test]
    fn save_rejects_dangling_active_index() {
        let store = make_store();
        let mut doc = sample_doc();
        doc.active_tab_index = 99;
        let err = session_save_with_store(store.as_ref(), doc).expect_err("must fail");
        assert!(err.contains("active_tab_index"), "unexpected: {err}");
    }

    #[test]
    fn save_rejects_locked_descriptor() {
        let store = make_store();
        let mut doc = sample_doc();
        doc.locked = true;
        let err = session_save_with_store(store.as_ref(), doc).expect_err("must fail");
        assert!(err.contains("locked"), "unexpected: {err}");
    }

    #[test]
    fn save_rejects_future_schema() {
        let store = make_store();
        let mut doc = sample_doc();
        doc.schema_version = CURRENT_SESSION_SCHEMA_VERSION + 1;
        assert!(session_save_with_store(store.as_ref(), doc).is_err());
    }

    #[test]
    fn session_delete_round_trip_removes_entry_and_relist_misses() {
        let store = make_store();
        let doc = sample_doc();
        let id = session_save_with_store(store.as_ref(), doc).expect("save");
        assert!(session_delete_with_store(store.as_ref(), &id).expect("delete"));
        assert!(
            session_list_with_store(store.as_ref())
                .iter()
                .all(|e| e.id != id),
            "re-list must miss the deleted id"
        );
        assert!(!session_delete_with_store(store.as_ref(), &id).expect("re-delete"));
        assert!(
            session_load_with_store(store.as_ref(), &id).is_err(),
            "load after delete must fail"
        );
    }

    #[test]
    fn session_delete_rejects_bad_ids() {
        let store = make_store();
        for bad in ["", "../evil", "a/b", "a\\b", "..", "."] {
            assert!(
                session_delete_with_store(store.as_ref(), bad).is_err(),
                "id: {bad}"
            );
        }
    }

    #[test]
    fn settings_round_trip_and_validation() {
        let store = make_store();
        let settings = settings_get_with_store(store.as_ref()).expect("get");
        let json = serde_json::to_string(&settings).expect("serialize");
        let back: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(settings.theme, back.theme);

        let err = settings_set_with_store(
            store.as_ref(),
            serde_json::json!({"no_such_key": true, "theme": "light"}),
        )
        .expect_err("unknown key must fail");
        assert!(err.contains("unknown settings key"), "unexpected: {err}");

        assert!(settings_set_with_store(store.as_ref(), serde_json::json!({"theme": 42})).is_err());
        assert!(
            settings_set_with_store(store.as_ref(), serde_json::json!({"auto_save": "yes"}))
                .is_err()
        );
        assert!(
            settings_set_with_store(store.as_ref(), serde_json::json!({"extra": [1, 2]})).is_err()
        );

        let updated = settings_set_with_store(
            store.as_ref(),
            serde_json::json!({
                "theme": "wave1d-test-theme",
                "tab_size": 2,
                "extra": {"suite": "1d"},
            }),
        )
        .expect("set");
        assert_eq!(updated.theme, "wave1d-test-theme");
        assert_eq!(updated.tab_size, Some(2));
        let reloaded = settings_get_with_store(store.as_ref()).expect("get");
        assert_eq!(reloaded.theme, "wave1d-test-theme");
    }

    #[test]
    fn default_desktop_store_uses_app_data_dir_and_migrates_legacy_json() {
        let db_path = crate::default_desktop_store_path();
        assert!(
            db_path.ends_with(Path::new("autocompare").join("store.redb"))
                || db_path.ends_with("store.redb")
        );
        assert!(!db_path.to_string_lossy().contains(".autocompare"));

        #[cfg(feature = "store-redb")]
        {
            let root = unique_path("startup-migrate");
            let data_dir = root.join("app-data");
            let legacy_dir = root.join("legacy-tmp");
            std::fs::create_dir_all(legacy_dir.join("sessions")).expect("mkdir legacy sessions");

            let mut legacy_doc = sample_doc();
            legacy_doc.locked = true;
            let raw_json = serde_json::to_string_pretty(&legacy_doc).expect("json");
            std::fs::write(
                legacy_dir
                    .join("sessions")
                    .join("sess-1700000000000-7.json"),
                raw_json,
            )
            .expect("write legacy session");

            let store = crate::open_store_with_migration(&data_dir, Some(&legacy_dir));
            assert!(data_dir.join("store.redb").is_file());
            assert!(legacy_dir.join("sessions.migrated").is_dir());

            let listed = session_list_with_store(store.as_ref());
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, "sess-1700000000000-7");
            assert!(listed[0].locked);

            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn report_export_writes_non_empty_tmp_files() {
        let doc = sample_doc();
        for format in ["html", "json", "md", "patch", "csv"] {
            let out = unique_path(&format!("report-1d.{format}"));
            let written = report_export(
                doc.clone(),
                format.to_string(),
                out.to_string_lossy().to_string(),
                None,
            )
            .expect("export");
            let content = std::fs::read_to_string(&written).expect("read");
            assert!(!content.is_empty(), "format: {format}");
            if format == "html" {
                assert!(content.contains("&lt;report&gt;"));
                assert!(!content.contains("<report>"));
            }
            if format == "md" {
                assert!(content.contains("# wave-1d <report> & check"));
            }
            if format == "json" {
                let parsed: SessionDocument = serde_json::from_str(&content).expect("parse");
                assert_eq!(parsed.tabs.len(), 2);
            }
            if format == "csv" {
                assert!(content.starts_with("Title,Type,Left,Right\n"));
            }
            let _ = std::fs::remove_file(&written);
        }
    }

    #[test]
    fn report_export_accepts_custom_rendered_body_and_rejects_escapes() {
        let doc = sample_doc();
        let out = unique_path("report-custom.patch");
        let patch = "--- a/left.txt\n+++ b/right.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n".to_string();
        let written = report_export(
            doc.clone(),
            "patch".to_string(),
            out.to_string_lossy().to_string(),
            Some(patch.clone()),
        )
        .expect("export custom patch");
        let content = std::fs::read_to_string(&written).expect("read");
        assert_eq!(content, patch);
        let _ = std::fs::remove_file(&written);

        let err = report_export(
            doc.clone(),
            "pdf".to_string(),
            out.to_string_lossy().to_string(),
            None,
        )
        .expect_err("unknown format must fail");
        assert!(err.contains("unknown report format"), "unexpected: {err}");
        let err = report_export(
            doc,
            "html".to_string(),
            "/etc/wave1d-evil.html".to_string(),
            None,
        )
        .expect_err("escaping tmp must fail");
        assert!(err.contains("temp directory"), "unexpected: {err}");
    }
}
