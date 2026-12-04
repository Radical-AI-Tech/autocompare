//! Backend-agnostic domain repository built over [`autocompare_store_api::StorageBackend`].
//!
//! Decouples session documents, workspace layouts, application settings,
//! event-sourced action logs, one-time legacy JSON directory migration, and
//! UI/session key-value preferences from concrete storage engines
//! (`MemoryStore`, `RedbStore`, OPFS, SQLite, etc.).

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use autocompare_store_api::{StorageBackend, tables};
use serde::{Deserialize, Serialize};

use crate::error::SessionError;
use crate::event_log::SessionEventLog;
use crate::session::{CURRENT_SESSION_SCHEMA_VERSION, SessionDocument};
use crate::settings::{AppSettings, CURRENT_SETTINGS_SCHEMA_VERSION};
use crate::workspace::WorkspaceDocument;

const GLOBAL_SETTINGS_KEY: &str = "app";

/// Lightweight summary of a persisted [`SessionDocument`] returned by [`SessionStore::list_sessions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSessionEntry {
    /// Stable session identifier.
    pub id: String,
    /// Optional user-assigned session name.
    pub name: Option<String>,
    /// Number of open comparison tabs in this session.
    pub tabs: u64,
    /// Whether the session is locked against accidental overwrite.
    pub locked: bool,
}

/// Summary of a one-time legacy JSON directory import performed by [`migrate_legacy_dir_into_store`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyMigrationReport {
    /// Number of legacy `sessions/*.json` documents imported into `tables::SESSIONS`.
    pub imported_sessions: usize,
    /// Number of legacy `sessions/*.json` documents skipped because that ID already existed in the store.
    pub skipped_existing_sessions: usize,
    /// Number of unreadable or malformed files encountered in `sessions/`.
    pub skipped_corrupt_sessions: usize,
    /// `true` if `settings.json` was imported into `tables::SETTINGS`.
    pub imported_settings: bool,
    /// Destination path (`sessions.migrated`) if a legacy `sessions/` directory was archived.
    pub renamed_sessions_dir: Option<PathBuf>,
    /// Destination path (`settings.json.migrated`) if a legacy `settings.json` file was archived.
    pub renamed_settings_file: Option<PathBuf>,
}

impl LegacyMigrationReport {
    /// Returns `true` only when at least one record was imported or archived.
    #[must_use]
    pub const fn has_changes(&self) -> bool {
        self.imported_sessions > 0
            || self.imported_settings
            || self.renamed_sessions_dir.is_some()
            || self.renamed_settings_file.is_some()
    }
}

/// Returns `true` when `dir` still contains an unmigrated `sessions/` folder or `settings.json`.
#[must_use]
pub fn has_legacy_json_artifacts(dir: &Path) -> bool {
    dir.join("sessions").is_dir() || dir.join("settings.json").is_file()
}

/// Deduplicates candidate `roots`, skips directories without legacy JSON artifacts,
/// and merges any imports into a single [`LegacyMigrationReport`].
///
/// # Errors
///
/// Propagates storage write or directory rename errors from [`migrate_legacy_dir_into_store`].
pub fn migrate_legacy_roots_into_store(
    roots: &[&Path],
    store: &dyn StorageBackend,
) -> Result<LegacyMigrationReport, SessionError> {
    let mut combined = LegacyMigrationReport::default();
    let mut seen: Vec<&Path> = Vec::with_capacity(roots.len());
    for &root in roots {
        if seen.contains(&root) || !has_legacy_json_artifacts(root) {
            continue;
        }
        seen.push(root);
        let step = migrate_legacy_dir_into_store(root, store)?;
        combined.imported_sessions = combined
            .imported_sessions
            .saturating_add(step.imported_sessions);
        combined.skipped_existing_sessions = combined
            .skipped_existing_sessions
            .saturating_add(step.skipped_existing_sessions);
        combined.skipped_corrupt_sessions = combined
            .skipped_corrupt_sessions
            .saturating_add(step.skipped_corrupt_sessions);
        combined.imported_settings |= step.imported_settings;
        if step.renamed_sessions_dir.is_some() {
            combined.renamed_sessions_dir = step.renamed_sessions_dir;
        }
        if step.renamed_settings_file.is_some() {
            combined.renamed_settings_file = step.renamed_settings_file;
        }
    }
    Ok(combined)
}

/// Validates safe record identifiers.
///
/// Rejects empty strings, `.` / `..`, leading or trailing whitespace, path
/// separators (`/` and `\`), NUL bytes, and control characters while allowing
/// all historical minted session IDs (`sess-<millis>-<seq>`, UUIDs) as well as
/// legacy user-named file stems (`Release 2.0 (Prod)`, `api+v2:staging`, etc.).
#[must_use]
pub fn is_valid_record_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.trim() == id
        && !id.chars().any(|c| c == '/' || c == '\\' || c.is_control())
}

/// Domain facade wrapping any [`StorageBackend`] plugin (`Box<dyn StorageBackend>` or `Arc<dyn StorageBackend>`).
#[derive(Clone)]
pub struct SessionStore {
    backend: Arc<dyn StorageBackend>,
}

impl std::fmt::Debug for SessionStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionStore").finish_non_exhaustive()
    }
}

impl SessionStore {
    /// Wraps a boxed [`StorageBackend`] plugin injected at startup.
    #[must_use]
    pub fn new(backend: Box<dyn StorageBackend>) -> Self {
        Self {
            backend: Arc::from(backend),
        }
    }

    /// Wraps an already shared [`StorageBackend`] handle.
    #[must_use]
    pub fn from_arc(backend: Arc<dyn StorageBackend>) -> Self {
        Self { backend }
    }

    /// Returns a reference to the underlying [`StorageBackend`] trait object.
    #[must_use]
    pub fn backend(&self) -> &dyn StorageBackend {
        self.backend.as_ref()
    }

    /// Lists all valid persisted sessions in ascending identifier order.
    ///
    /// Unreadable or corrupt records are skipped so listing never fails due to a single bad entry.
    pub fn list_sessions(&self) -> Vec<StoredSessionEntry> {
        list_sessions_in(self.backend.as_ref())
    }

    /// Loads and schema-migrates a [`SessionDocument`] by `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `id` is invalid, absent, corrupt, or from a newer schema version.
    pub fn load_session(&self, id: &str) -> Result<SessionDocument, SessionError> {
        load_session_in(self.backend.as_ref(), id)
    }

    /// Validates and persists `doc` under `id`. Refuses locked sessions unless unlocked first.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] on validation, lock guard, serialization, or backend errors.
    pub fn save_session(&self, id: &str, doc: &SessionDocument) -> Result<(), SessionError> {
        save_session_in(self.backend.as_ref(), id, doc)
    }

    /// Deletes a session by `id`, returning `Ok(true)` if an entry existed and was removed,
    /// or `Ok(false)` if no entry existed under `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `id` is invalid or the backend fails.
    pub fn delete_session(&self, id: &str) -> Result<bool, SessionError> {
        delete_session_in(self.backend.as_ref(), id)
    }

    /// Loads persisted [`AppSettings`], returning [`AppSettings::default`] when none are stored yet.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if stored JSON is corrupt or uses a newer schema version.
    pub fn load_settings(&self) -> Result<AppSettings, SessionError> {
        load_settings_in(self.backend.as_ref())
    }

    /// Persists [`AppSettings`] unconditionally (callers enforce `locked` before mutating).
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if serialization or backend storage fails.
    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), SessionError> {
        save_settings_in(self.backend.as_ref(), settings)
    }

    /// Loads and migrates a [`WorkspaceDocument`] by `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `id` is invalid, absent, or corrupt.
    pub fn load_workspace(&self, id: &str) -> Result<WorkspaceDocument, SessionError> {
        load_workspace_in(self.backend.as_ref(), id)
    }

    /// Saves a [`WorkspaceDocument`] under `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `id` is invalid, serialization fails, or the backend fails.
    pub fn save_workspace(
        &self,
        id: &str,
        workspace: &WorkspaceDocument,
    ) -> Result<(), SessionError> {
        save_workspace_in(self.backend.as_ref(), id, workspace)
    }

    /// Loads an append-only [`SessionEventLog`] from `tables::EVENT_LOGS` (returns an empty log if absent).
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `session_id` is invalid or stored `.jsonl` is corrupt.
    pub fn load_event_log(&self, session_id: &str) -> Result<SessionEventLog, SessionError> {
        load_event_log_in(self.backend.as_ref(), session_id)
    }

    /// Saves active events of a [`SessionEventLog`] to `tables::EVENT_LOGS`.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] if `session_id` is invalid or persistence fails.
    pub fn save_event_log(&self, log: &SessionEventLog) -> Result<(), SessionError> {
        save_event_log_in(self.backend.as_ref(), log)
    }

    /// Imports legacy `sessions/*.json` and `settings.json` from `legacy_root` once,
    /// renaming migrated paths with a `.migrated` suffix so subsequent startups skip them.
    ///
    /// # Errors
    ///
    /// Returns [`SessionError`] on underlying storage write or filesystem rename failure.
    pub fn migrate_legacy_dir(
        &self,
        legacy_root: &Path,
    ) -> Result<LegacyMigrationReport, SessionError> {
        migrate_legacy_dir_into_store(legacy_root, self.backend.as_ref())
    }
}

fn validate_session_structure(doc: &SessionDocument) -> Result<(), SessionError> {
    if doc.schema_version > CURRENT_SESSION_SCHEMA_VERSION {
        return Err(SessionError::UnsupportedVersion {
            found: doc.schema_version,
            max_supported: CURRENT_SESSION_SCHEMA_VERSION,
        });
    }
    if !doc.tabs.is_empty() && doc.active_tab_index >= doc.tabs.len() {
        return Err(SessionError::CorruptInput(
            "active_tab_index is out of range for the tab list".to_string(),
        ));
    }
    for tab in &doc.tabs {
        if tab.id.is_empty() {
            return Err(SessionError::CorruptInput(
                "session tab id must not be empty".to_string(),
            ));
        }
    }
    Ok(())
}

fn unique_migrated_target(source: &Path) -> PathBuf {
    let mut base: OsString = source.as_os_str().to_owned();
    base.push(".migrated");
    let primary = PathBuf::from(&base);
    if !primary.exists() {
        return primary;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1);
    let mut stamped = base;
    stamped.push(format!(".{stamp}"));
    PathBuf::from(stamped)
}

/// Scans `legacy_root` for pre-plugin `sessions/*.json` and `settings.json` files,
/// imports them idempotently into `store` (including `locked: true` sessions), and
/// renames `sessions` → `sessions.migrated` and `settings.json` → `settings.json.migrated`.
///
/// Missing directories are a clean no-op (`Ok(LegacyMigrationReport::default())`).
/// Original files are preserved inside the `.migrated` path and never deleted.
///
/// # Errors
///
/// Returns [`SessionError`] if writing to `store` or renaming the legacy directory fails.
pub fn migrate_legacy_dir_into_store(
    legacy_root: &Path,
    store: &dyn StorageBackend,
) -> Result<LegacyMigrationReport, SessionError> {
    let mut report = LegacyMigrationReport::default();
    if !legacy_root.exists() {
        return Ok(report);
    }

    let sessions_dir = legacy_root.join("sessions");
    if sessions_dir.is_dir() {
        let mut json_files: Vec<PathBuf> = Vec::new();
        for entry_res in fs::read_dir(&sessions_dir)? {
            let Ok(entry) = entry_res else {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !ext.eq_ignore_ascii_case("json") {
                // Ignore atomic write `.tmp` leftovers or unrelated files
                continue;
            }
            json_files.push(path);
        }
        json_files.sort();

        for file_path in json_files {
            let Some(stem) = file_path.file_stem().and_then(|s| s.to_str()) else {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            };
            if !is_valid_record_id(stem) {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            }
            if store.get(tables::SESSIONS, stem)?.is_some() {
                report.skipped_existing_sessions =
                    report.skipped_existing_sessions.saturating_add(1);
                continue;
            }
            let Ok(raw) = fs::read_to_string(&file_path) else {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            };
            let Ok(doc) = SessionDocument::from_json(&raw) else {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            };
            if validate_session_structure(&doc).is_err() {
                report.skipped_corrupt_sessions = report.skipped_corrupt_sessions.saturating_add(1);
                continue;
            }
            // Write directly via store.put so locked legacy sessions (doc.locked == true)
            // migrate faithfully without tripping the UI overwrite guard in save_session_in.
            let mut normalized = doc;
            normalized.schema_version = CURRENT_SESSION_SCHEMA_VERSION;
            let encoded = normalized.to_json_pretty()?;
            store.put(tables::SESSIONS, stem, encoded.as_bytes())?;
            report.imported_sessions = report.imported_sessions.saturating_add(1);
        }

        let target = unique_migrated_target(&sessions_dir);
        fs::rename(&sessions_dir, &target)?;
        report.renamed_sessions_dir = Some(target);
    }

    let settings_file = legacy_root.join("settings.json");
    if settings_file.is_file() {
        let already_in_store = store.get(tables::SETTINGS, GLOBAL_SETTINGS_KEY)?.is_some();
        let mut archive = already_in_store;
        if !already_in_store
            && let Ok(raw) = fs::read_to_string(&settings_file)
            && let Ok(settings) = AppSettings::from_json(&raw)
            && settings.schema_version <= CURRENT_SETTINGS_SCHEMA_VERSION
        {
            save_settings_in(store, &settings)?;
            report.imported_settings = true;
            archive = true;
        }
        if archive {
            let target = unique_migrated_target(&settings_file);
            fs::rename(&settings_file, &target)?;
            report.renamed_settings_file = Some(target);
        }
    }

    Ok(report)
}

/// Lists all valid sessions stored in `store`.
pub fn list_sessions_in(store: &dyn StorageBackend) -> Vec<StoredSessionEntry> {
    let Ok(keys) = store.list(tables::SESSIONS) else {
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(keys.len());
    for id in keys {
        if !is_valid_record_id(&id) {
            continue;
        }
        let Ok(Some(bytes)) = store.get(tables::SESSIONS, &id) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let Ok(doc) = SessionDocument::from_json(text) else {
            continue;
        };
        entries.push(StoredSessionEntry {
            id,
            name: doc.name,
            tabs: doc.tabs.len() as u64,
            locked: doc.locked,
        });
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}

/// Loads a [`SessionDocument`] from `store` by `id`.
///
/// # Errors
///
/// Returns [`SessionError`] if `id` is invalid, absent, corrupt, or unsupported.
pub fn load_session_in(
    store: &dyn StorageBackend,
    id: &str,
) -> Result<SessionDocument, SessionError> {
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "unknown session id '{id}'"
        )));
    }
    let Some(bytes) = store.get(tables::SESSIONS, id)? else {
        return Err(SessionError::NotFound(format!("session '{id}' not found")));
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| SessionError::CorruptInput(format!("session '{id}' invalid UTF-8: {e}")))?;
    SessionDocument::from_json(text)
}

/// Validates and writes a [`SessionDocument`] into `store` under `id`.
///
/// # Errors
///
/// Returns [`SessionError`] if validation fails, `doc` is locked, or the backend fails.
pub fn save_session_in(
    store: &dyn StorageBackend,
    id: &str,
    doc: &SessionDocument,
) -> Result<(), SessionError> {
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "invalid session id '{id}'"
        )));
    }
    validate_session_structure(doc)?;
    if doc.locked {
        return Err(SessionError::CorruptInput(
            "session is locked against overwrite".to_string(),
        ));
    }
    let mut normalized = doc.clone();
    normalized.schema_version = CURRENT_SESSION_SCHEMA_VERSION;
    let json = normalized.to_json_pretty()?;
    store.put(tables::SESSIONS, id, json.as_bytes())?;
    Ok(())
}

/// Deletes a [`SessionDocument`] from `store` by `id`.
///
/// # Errors
///
/// Returns [`SessionError`] if `id` is invalid or the backend fails.
pub fn delete_session_in(store: &dyn StorageBackend, id: &str) -> Result<bool, SessionError> {
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "unknown session id '{id}'"
        )));
    }
    let existed = store.get(tables::SESSIONS, id)?.is_some();
    if existed {
        store.del(tables::SESSIONS, id)?;
    }
    let _ = store.del(tables::EVENT_LOGS, id);
    Ok(existed)
}

/// Loads [`AppSettings`] from `store`, returning defaults if nothing has been stored yet.
///
/// # Errors
///
/// Returns [`SessionError`] if stored bytes are corrupt or use a newer schema version.
pub fn load_settings_in(store: &dyn StorageBackend) -> Result<AppSettings, SessionError> {
    let Some(bytes) = store.get(tables::SETTINGS, GLOBAL_SETTINGS_KEY)? else {
        return Ok(AppSettings::default());
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| SessionError::CorruptInput(format!("settings invalid UTF-8: {e}")))?;
    AppSettings::from_json(text)
}

/// Writes [`AppSettings`] to `store`.
///
/// # Errors
///
/// Returns [`SessionError`] if `schema_version` is unsupported or backend storage fails.
pub fn save_settings_in(
    store: &dyn StorageBackend,
    settings: &AppSettings,
) -> Result<(), SessionError> {
    if settings.schema_version > CURRENT_SETTINGS_SCHEMA_VERSION {
        return Err(SessionError::UnsupportedVersion {
            found: settings.schema_version,
            max_supported: CURRENT_SETTINGS_SCHEMA_VERSION,
        });
    }
    let json = settings.to_json_pretty()?;
    store.put(tables::SETTINGS, GLOBAL_SETTINGS_KEY, json.as_bytes())?;
    Ok(())
}

/// Loads a [`WorkspaceDocument`] from `store` by `id`.
///
/// # Errors
///
/// Returns [`SessionError`] if `id` is invalid, absent, or corrupt.
pub fn load_workspace_in(
    store: &dyn StorageBackend,
    id: &str,
) -> Result<WorkspaceDocument, SessionError> {
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "invalid workspace id '{id}'"
        )));
    }
    let Some(bytes) = store.get(tables::WORKSPACES, id)? else {
        return Err(SessionError::NotFound(format!(
            "workspace '{id}' not found"
        )));
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| SessionError::CorruptInput(format!("workspace '{id}' invalid UTF-8: {e}")))?;
    WorkspaceDocument::from_json(text)
}

/// Saves a [`WorkspaceDocument`] into `store` under `id`.
///
/// # Errors
///
/// Returns [`SessionError`] if `id` is invalid, locked, or backend storage fails.
pub fn save_workspace_in(
    store: &dyn StorageBackend,
    id: &str,
    workspace: &WorkspaceDocument,
) -> Result<(), SessionError> {
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "invalid workspace id '{id}'"
        )));
    }
    if workspace.locked {
        return Err(SessionError::CorruptInput(
            "workspace is locked against overwrite".to_string(),
        ));
    }
    let json = workspace.to_json_pretty()?;
    store.put(tables::WORKSPACES, id, json.as_bytes())?;
    Ok(())
}

/// Loads a [`SessionEventLog`] from `store` (returns an empty log when none is stored yet).
///
/// # Errors
///
/// Returns [`SessionError`] if `session_id` is invalid or stored `.jsonl` is corrupt.
pub fn load_event_log_in(
    store: &dyn StorageBackend,
    session_id: &str,
) -> Result<SessionEventLog, SessionError> {
    if !is_valid_record_id(session_id) {
        return Err(SessionError::CorruptInput(format!(
            "invalid session id '{session_id}'"
        )));
    }
    let Some(bytes) = store.get(tables::EVENT_LOGS, session_id)? else {
        return Ok(SessionEventLog::new(session_id));
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| SessionError::CorruptInput(format!("event log invalid UTF-8: {e}")))?;
    SessionEventLog::from_jsonl(session_id, text)
}

/// Saves a [`SessionEventLog`] into `store`.
///
/// # Errors
///
/// Returns [`SessionError`] if `session_id` is invalid or backend storage fails.
pub fn save_event_log_in(
    store: &dyn StorageBackend,
    log: &SessionEventLog,
) -> Result<(), SessionError> {
    let id = log.session_id();
    if !is_valid_record_id(id) {
        return Err(SessionError::CorruptInput(format!(
            "invalid session id '{id}'"
        )));
    }
    let jsonl = log.to_jsonl()?;
    store.put(tables::EVENT_LOGS, id, jsonl.as_bytes())?;
    Ok(())
}

/// Reads a UTF-8 value from an allowed frontend key-value scope (`"ui_prefs"` or `"ephemeral"`).
///
/// # Errors
///
/// Returns [`SessionError`] if `scope` is disallowed, `key` is invalid, or stored bytes are invalid UTF-8.
pub fn kv_get_in(
    store: &dyn StorageBackend,
    scope: &str,
    key: &str,
) -> Result<Option<String>, SessionError> {
    let table = resolve_kv_scope(scope)?;
    let Some(bytes) = store.get(table, key)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|e| {
        SessionError::CorruptInput(format!("non-UTF8 value in '{scope}:{key}': {e}"))
    })?;
    Ok(Some(text.to_string()))
}

/// Writes a UTF-8 value into an allowed frontend key-value scope (`"ui_prefs"` or `"ephemeral"`).
///
/// # Errors
///
/// Returns [`SessionError`] if `scope` is disallowed, `key` is invalid, or backend storage fails.
pub fn kv_put_in(
    store: &dyn StorageBackend,
    scope: &str,
    key: &str,
    value: &str,
) -> Result<(), SessionError> {
    let table = resolve_kv_scope(scope)?;
    store.put(table, key, value.as_bytes())?;
    Ok(())
}

/// Deletes a key from an allowed frontend key-value scope (`"ui_prefs"` or `"ephemeral"`).
///
/// # Errors
///
/// Returns [`SessionError`] if `scope` is disallowed, `key` is invalid, or backend storage fails.
pub fn kv_del_in(store: &dyn StorageBackend, scope: &str, key: &str) -> Result<(), SessionError> {
    let table = resolve_kv_scope(scope)?;
    store.del(table, key)?;
    Ok(())
}

/// Lists keys in an allowed frontend key-value scope (`"ui_prefs"` or `"ephemeral"`).
///
/// # Errors
///
/// Returns [`SessionError`] if `scope` is disallowed or backend listing fails.
pub fn kv_list_in(store: &dyn StorageBackend, scope: &str) -> Result<Vec<String>, SessionError> {
    let table = resolve_kv_scope(scope)?;
    Ok(store.list(table)?)
}

fn resolve_kv_scope(scope: &str) -> Result<&'static str, SessionError> {
    match scope.trim() {
        "ui_prefs" | "prefs" | "local" => Ok(tables::UI_PREFS),
        "ephemeral" | "session" => Ok(tables::EPHEMERAL),
        other => Err(SessionError::CorruptInput(format!(
            "unsupported kv scope '{other}'; expected 'ui_prefs' or 'ephemeral'"
        ))),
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
    use crate::event_log::SessionEventKind;
    use crate::session::SessionTab;
    use autocompare_store_api::MemoryStore;

    #[test]
    fn session_settings_event_log_and_kv_roundtrip_over_trait_object() {
        let store = SessionStore::new(Box::new(MemoryStore::new()));

        let doc = SessionDocument::with_tabs(vec![SessionTab::new_text(
            "t1",
            "Left vs Right",
            "/a.rs",
            "/b.rs",
        )])
        .with_name("Feature Review");
        store.save_session("sess-01", &doc).expect("save session");

        let listed = store.list_sessions();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "sess-01");
        assert_eq!(listed[0].tabs, 1);

        let loaded = store.load_session("sess-01").expect("load session");
        assert_eq!(loaded, doc);

        // Settings defaults -> update -> reload
        let mut settings = store.load_settings().expect("default settings");
        assert_eq!(settings.theme, "dark");
        settings.theme = "light".to_string();
        store.save_settings(&settings).expect("save settings");
        assert_eq!(
            store.load_settings().expect("reload settings").theme,
            "light"
        );

        // Event log persistence
        let mut log = store.load_event_log("sess-01").expect("empty log");
        log.append(SessionEventKind::PathsChanged {
            left: "/a.rs".to_string(),
            right: "/b.rs".to_string(),
            base: None,
        });
        store.save_event_log(&log).expect("save log");
        let replayed = store
            .load_event_log("sess-01")
            .expect("reload log")
            .replay();
        assert_eq!(replayed.left, "/a.rs");

        // Scoped KV ("ui_prefs" + "ephemeral")
        kv_put_in(store.backend(), "ui_prefs", "pinned", "[\"sess-01\"]").expect("put ui_pref");
        kv_put_in(store.backend(), "session", "draft_scroll", "420").expect("put session");
        assert_eq!(
            kv_get_in(store.backend(), "ui_prefs", "pinned").expect("get ui_pref"),
            Some("[\"sess-01\"]".to_string())
        );
        assert_eq!(
            kv_get_in(store.backend(), "ephemeral", "draft_scroll").expect("get session"),
            Some("420".to_string())
        );
        assert_eq!(
            kv_list_in(store.backend(), "ui_prefs").expect("list"),
            vec!["pinned".to_string()]
        );

        // Delete session also cleans up its event log
        assert!(store.delete_session("sess-01").expect("delete"));
        assert!(!store.delete_session("sess-01").expect("idempotent delete"));
        assert!(store.load_session("sess-01").is_err());
        assert_eq!(
            store
                .load_event_log("sess-01")
                .expect("cleaned log")
                .all_events()
                .len(),
            0
        );
    }

    #[test]
    fn legacy_minted_and_custom_session_id_formats_round_trip() {
        let store = SessionStore::new(Box::new(MemoryStore::new()));
        let doc = SessionDocument::with_tabs(vec![SessionTab::new_text(
            "t1", "Compare", "/l.txt", "/r.txt",
        )]);

        // Historical minted IDs, UUIDs, colons, pluses, parentheses, spaces, and Unicode stems
        let valid_legacy_ids = [
            "sess-1732849201923-1",
            "sess-0-999999",
            "550e8400-e29b-41d4-a716-446655440000",
            "Release 2.0 (Prod)",
            "api+v2:staging@eu",
            "प्रोडक्शन-डिफ़-01",
        ];
        for id in valid_legacy_ids {
            assert!(is_valid_record_id(id), "expected valid legacy id: {id}");
            store.save_session(id, &doc).expect("save legacy id");
            assert_eq!(store.load_session(id).expect("load legacy id"), doc);
        }
        assert_eq!(store.list_sessions().len(), valid_legacy_ids.len());

        // Traversal, separators, NULs, control chars, and untrimmed whitespace must fail
        let bad_ids = [
            "",
            ".",
            "..",
            "../evil",
            "sub/id",
            "sub\\id",
            "bad\0id",
            "bad\nid",
            " leading",
            "trailing ",
        ];
        for bad in bad_ids {
            assert!(!is_valid_record_id(bad), "expected rejected id: {bad:?}");
            assert!(store.save_session(bad, &doc).is_err());
            assert!(store.load_session(bad).is_err());
        }
    }

    #[test]
    fn migrates_legacy_sessions_and_settings_once_and_renames_to_migrated() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(1);
        let root = std::env::temp_dir().join(format!(
            "autocompare-legacy-migrate-{}-{unique}",
            std::process::id()
        ));
        let sessions_dir = root.join("sessions");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&sessions_dir).expect("mkdir sessions");

        // 1. Unlocked v0 legacy session (tests schema v0->v1 + minted ID)
        let unlocked = r#"{
            "schema_version": 0,
            "name": "Legacy Unlocked",
            "active_tab_index": 0,
            "locked": false,
            "tabs": [{"id": "t1", "title": "Main", "session_type": "text"}]
        }"#;
        fs::write(sessions_dir.join("sess-1700000000123-1.json"), unlocked).expect("write s1");

        // 2. Locked legacy session with spaces & parens in filename stem
        let locked = r#"{
            "schema_version": 1,
            "name": "Prod Baseline (Locked)",
            "active_tab_index": 0,
            "locked": true,
            "tabs": [{"id": "t2", "title": "Prod", "session_type": "folder"}]
        }"#;
        fs::write(sessions_dir.join("Prod Baseline (1).json"), locked).expect("write locked");

        // 3. Corrupt file + atomic `.tmp` leftover (must be skipped safely without aborting)
        fs::write(sessions_dir.join("corrupt.json"), "{not-valid-json").expect("write corrupt");
        fs::write(sessions_dir.join("sess-staging.json.tmp"), unlocked).expect("write tmp");

        // 4. Legacy settings.json
        let legacy_settings = r#"{
            "schema_version": 1,
            "theme": "light",
            "keymap": "vim",
            "tab_size": 2,
            "auto_save": true,
            "show_line_numbers": false
        }"#;
        fs::write(root.join("settings.json"), legacy_settings).expect("write settings");

        let store = SessionStore::new(Box::new(MemoryStore::new()));
        let rep = store.migrate_legacy_dir(&root).expect("migrate legacy dir");

        assert_eq!(rep.imported_sessions, 2);
        assert_eq!(rep.skipped_existing_sessions, 0);
        assert_eq!(rep.skipped_corrupt_sessions, 1);
        assert!(rep.imported_settings);
        assert!(!sessions_dir.exists(), "sessions/ must be renamed away");
        assert!(root.join("sessions.migrated").is_dir());
        assert!(
            root.join("sessions.migrated")
                .join("corrupt.json")
                .is_file(),
            "corrupt file preserved inside sessions.migrated/"
        );
        assert!(!root.join("settings.json").exists());
        assert!(root.join("settings.json.migrated").is_file());

        // Verify both unlocked and locked sessions are live in the store
        let s1 = store
            .load_session("sess-1700000000123-1")
            .expect("load unlocked");
        assert_eq!(s1.name.as_deref(), Some("Legacy Unlocked"));
        assert_eq!(s1.schema_version, CURRENT_SESSION_SCHEMA_VERSION);

        let s2 = store
            .load_session("Prod Baseline (1)")
            .expect("load locked");
        assert!(s2.locked);
        assert_eq!(s2.name.as_deref(), Some("Prod Baseline (Locked)"));

        let loaded_settings = store.load_settings().expect("load migrated settings");
        assert_eq!(loaded_settings.theme, "light");
        assert_eq!(loaded_settings.keymap, "vim");
        assert_eq!(loaded_settings.tab_size, Some(2));

        // Second startup pass is an instant no-op
        let rep2 = store.migrate_legacy_dir(&root).expect("second pass");
        assert_eq!(rep2, LegacyMigrationReport::default());

        let _ = fs::remove_dir_all(&root);
    }
}
