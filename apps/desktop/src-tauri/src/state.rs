#![forbid(unsafe_code)]

//! In-memory desktop session cache and injected compile-time plugin handles
//! ([`StorageBackend`], [`ComparatorRegistry`], [`GrammarRegistry`],
//! [`VfsPluginRegistry`], and [`FormatPluginRegistry`]).
//!
//! # Paged-fetch rule (locked for Wave 1)
//!
//! The front end MUST page large content through commands with explicit
//! `(offset, limit)` windows. `AppState` never holds full file bytes, and
//! no command may serialize a whole file over IPC -- pages only. This keeps
//! the WebView responsive for multi-megabyte inputs and bounds every IPC
//! payload regardless of file size.
//!
//! # Compile-time plugin rule
//!
//! `AppState` holds trait-object handles (`Arc<dyn StorageBackend>`,
//! [`ComparatorRegistry`], [`GrammarRegistry`], [`VfsPluginRegistry`], and
//! hot-reloadable [`FormatPluginRegistry`]) injected at startup. Command
//! handlers never know which concrete storage, VFS, or converter crate is active.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use autocompare_comparator_api::ComparatorRegistry;
use autocompare_compare::{
    FORMATS_TOML_FILENAME, default_comparator_registry, default_format_plugin_registry,
    save_formats_toml_file,
};
use autocompare_diff::default_grammar_registry;
use autocompare_format_api::FormatPluginRegistry;
use autocompare_grammar_api::GrammarRegistry;
use autocompare_store_api::{MemoryStore, StorageBackend};
use autocompare_vfs::default_vfs_plugin_registry;
use autocompare_vfs_api::VfsPluginRegistry;
use serde::{Deserialize, Serialize};

/// Opaque session identifier shared with the front end (`SessionId` DTO).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionId(pub String);

impl SessionId {
    pub fn new(id: String) -> Self {
        Self(id)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Skeleton cache entry. Wave 1 extends this with kind-specific metadata
/// (never raw file bytes -- see the paged-fetch rule above).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedSession {
    pub id: SessionId,
    /// Session kind label; Wave 1 locks this to the engine `SessionKind`
    /// serde names.
    pub kind: String,
    pub name: String,
    pub locked: bool,
    /// Number of fetched pages currently held for this session.
    pub page_count: u64,
}

/// Shared Tauri state holding active [`StorageBackend`], [`ComparatorRegistry`],
/// [`GrammarRegistry`], [`VfsPluginRegistry`], hot-reloadable [`FormatPluginRegistry`],
/// and in-memory comparison session map.
pub struct AppState {
    store: Arc<dyn StorageBackend>,
    comparators: ComparatorRegistry,
    grammars: GrammarRegistry,
    vfs: VfsPluginRegistry,
    data_dir: PathBuf,
    format_config_path: PathBuf,
    base_formats: FormatPluginRegistry,
    formats: RwLock<FormatPluginRegistry>,
    sessions: Mutex<HashMap<SessionId, CachedSession>>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("cached_sessions", &self.len())
            .field("comparators", &self.comparators.len())
            .field("grammars", &self.grammars.len())
            .field("vfs_providers", &self.vfs.len())
            .field("formats", &self.formats().len())
            .field("format_config_path", &self.format_config_path)
            .finish_non_exhaustive()
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::with_store(Box::new(MemoryStore::new()))
    }
}

impl AppState {
    /// Creates `AppState` wired to `store` and default built-in plugin registries.
    #[must_use]
    pub fn with_store(store: Box<dyn StorageBackend>) -> Self {
        Self::with_all_plugins(
            store,
            default_comparator_registry(),
            default_grammar_registry(),
        )
    }

    /// Creates `AppState` wired to `store` and `comparators` with default grammar/VFS/format registries.
    #[must_use]
    pub fn with_plugins(store: Box<dyn StorageBackend>, comparators: ComparatorRegistry) -> Self {
        Self::with_all_plugins(store, comparators, default_grammar_registry())
    }

    /// Creates `AppState` wired to explicitly injected storage, comparator, and grammar plugins.
    #[must_use]
    pub fn with_all_plugins(
        store: Box<dyn StorageBackend>,
        comparators: ComparatorRegistry,
        grammars: GrammarRegistry,
    ) -> Self {
        let data_dir = crate::default_desktop_data_dir();
        let format_config_path = crate::default_desktop_format_config_path(&data_dir);
        let base_formats = default_format_plugin_registry();
        let (initial_formats, warnings) =
            crate::reload_desktop_format_registry(&base_formats, &data_dir, &format_config_path);
        for warning in warnings {
            eprintln!("desktop: format config warning: {warning}");
        }
        Self {
            store: Arc::from(store),
            comparators,
            grammars,
            vfs: default_vfs_plugin_registry(),
            data_dir,
            format_config_path,
            base_formats,
            formats: RwLock::new(initial_formats),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Creates `AppState` auto-loading and saving `autocompare.formats.toml` under `data_dir`.
    #[must_use]
    pub fn with_store_and_data_dir(store: Box<dyn StorageBackend>, data_dir: &Path) -> Self {
        let format_config_path = data_dir.join(FORMATS_TOML_FILENAME);
        let base_formats = default_format_plugin_registry();
        let (initial_formats, warnings) =
            crate::reload_desktop_format_registry(&base_formats, data_dir, &format_config_path);
        for warning in warnings {
            eprintln!("desktop: format config warning: {warning}");
        }
        Self {
            store: Arc::from(store),
            comparators: default_comparator_registry(),
            grammars: default_grammar_registry(),
            vfs: default_vfs_plugin_registry(),
            data_dir: data_dir.to_path_buf(),
            format_config_path,
            base_formats,
            formats: RwLock::new(initial_formats),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Creates `AppState` wired to all five explicitly injected compile-time plugin registries.
    #[must_use]
    pub fn with_registries(
        store: Box<dyn StorageBackend>,
        comparators: ComparatorRegistry,
        grammars: GrammarRegistry,
        vfs: VfsPluginRegistry,
        formats: FormatPluginRegistry,
    ) -> Self {
        let data_dir = crate::default_desktop_data_dir();
        let format_config_path = crate::default_desktop_format_config_path(&data_dir);
        Self {
            store: Arc::from(store),
            comparators,
            grammars,
            vfs,
            data_dir,
            format_config_path,
            base_formats: formats.clone(),
            formats: RwLock::new(formats),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Borrows the active [`StorageBackend`] plugin.
    #[must_use]
    pub fn store(&self) -> &dyn StorageBackend {
        self.store.as_ref()
    }

    /// Borrows the active [`ComparatorRegistry`].
    #[must_use]
    pub const fn comparators(&self) -> &ComparatorRegistry {
        &self.comparators
    }

    /// Borrows the active [`GrammarRegistry`].
    #[must_use]
    pub const fn grammars(&self) -> &GrammarRegistry {
        &self.grammars
    }

    /// Borrows the active [`VfsPluginRegistry`].
    #[must_use]
    pub const fn vfs(&self) -> &VfsPluginRegistry {
        &self.vfs
    }

    /// Returns a lock-free `Arc`-cloned snapshot of the active [`FormatPluginRegistry`].
    #[must_use]
    pub fn formats(&self) -> FormatPluginRegistry {
        match self.formats.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Returns the target `autocompare.formats.toml` path written by `format_save_config`.
    #[must_use]
    pub fn format_config_path(&self) -> &Path {
        &self.format_config_path
    }

    /// Validates and writes `toml_text` to [`Self::format_config_path`], then hot-reloads
    /// the active [`FormatPluginRegistry`] in memory.
    ///
    /// # Errors
    ///
    /// Returns an error message without modifying disk or registry state if `toml_text` is invalid.
    pub fn save_and_reload_formats_toml(
        &self,
        toml_text: &str,
    ) -> Result<(usize, FormatPluginRegistry, Vec<String>), String> {
        let rules_saved = save_formats_toml_file(&self.format_config_path, toml_text)?;
        let (reloaded, warnings) = crate::reload_desktop_format_registry(
            &self.base_formats,
            &self.data_dir,
            &self.format_config_path,
        );
        match self.formats.write() {
            Ok(mut guard) => *guard = reloaded.clone(),
            Err(poisoned) => *poisoned.into_inner() = reloaded.clone(),
        }
        Ok((rules_saved, reloaded, warnings))
    }

    /// Reads the highest-precedence external `autocompare.formats.toml` on disk and hot-reloads
    /// the active [`FormatPluginRegistry`] in memory so external edits immediately take effect.
    #[must_use]
    pub fn load_and_reload_formats_toml(
        &self,
    ) -> (Option<PathBuf>, String, FormatPluginRegistry, Vec<String>) {
        let (loaded_opt, mut warnings) =
            crate::load_desktop_effective_formats_toml(&self.data_dir, &self.format_config_path);
        let (reloaded, reload_warnings) = crate::reload_desktop_format_registry(
            &self.base_formats,
            &self.data_dir,
            &self.format_config_path,
        );
        for w in reload_warnings {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        match self.formats.write() {
            Ok(mut guard) => *guard = reloaded.clone(),
            Err(poisoned) => *poisoned.into_inner() = reloaded.clone(),
        }
        let (source_path, toml_text) = match loaded_opt {
            Some((p, t)) => (Some(p), t),
            None => (None, String::new()),
        };
        (source_path, toml_text, reloaded, warnings)
    }

    pub fn insert(&self, session: CachedSession) -> bool {
        match self.sessions.lock() {
            Ok(mut guard) => {
                guard.insert(session.id.clone(), session);
                true
            }
            Err(_) => false,
        }
    }

    pub fn get(&self, id: &SessionId) -> Option<CachedSession> {
        match self.sessions.lock() {
            Ok(guard) => guard.get(id).cloned(),
            Err(_) => None,
        }
    }

    pub fn remove(&self, id: &SessionId) -> bool {
        match self.sessions.lock() {
            Ok(mut guard) => guard.remove(id).is_some(),
            Err(_) => false,
        }
    }

    pub fn len(&self) -> usize {
        match self.sessions.lock() {
            Ok(guard) => guard.len(),
            Err(_) => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autocompare_store_api::tables;

    fn sample(id: &str) -> CachedSession {
        CachedSession {
            id: SessionId::new(id.to_string()),
            kind: "TextCompare".to_string(),
            name: id.to_string(),
            locked: false,
            page_count: 0,
        }
    }

    #[test]
    fn insert_get_remove_round_trip() {
        let state = AppState::default();
        assert!(state.is_empty());
        assert!(state.insert(sample("a")));
        assert_eq!(state.len(), 1);
        let fetched = state.get(&SessionId::new("a".to_string()));
        assert!(fetched.is_some());
        assert!(state.remove(&SessionId::new("a".to_string())));
        assert!(state.is_empty());
    }

    #[test]
    fn missing_session_returns_none() {
        let state = AppState::default();
        assert!(state.get(&SessionId::new("nope".to_string())).is_none());
        assert!(!state.remove(&SessionId::new("nope".to_string())));
    }

    #[test]
    fn injected_store_comparator_grammar_vfs_and_format_plugins_round_trip() {
        let state = AppState::with_store(Box::new(MemoryStore::new()));
        assert!(
            state
                .store()
                .put(tables::UI_PREFS, "theme", b"dark")
                .is_ok()
        );
        assert_eq!(
            state.store().get(tables::UI_PREFS, "theme"),
            Ok(Some(b"dark".to_vec()))
        );
        assert_eq!(state.comparators().len(), 6);
        assert_eq!(state.comparators().infer_for_paths(&["/a.csv"]), "table");
        assert_eq!(state.grammars().len(), 21);
        assert_eq!(
            state
                .grammars()
                .resolve_for_path("/src/lib.rs")
                .map(|d| d.id),
            Some("rust".to_string())
        );
        assert_eq!(state.vfs().len(), 4);
        assert!(state.vfs().supports("zip"));
        assert!(!state.formats().is_empty());
        assert!(state.formats().descriptor_for_path("app.json").is_some());
    }

    #[test]
    fn app_state_auto_loads_and_hot_reloads_formats_toml_from_data_dir() {
        let dir =
            std::env::temp_dir().join(format!("autocompare-appstate-fmt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let toml_path = dir.join(autocompare_compare::FORMATS_TOML_FILENAME);
        assert!(
            std::fs::write(
                &toml_path,
                "[[format]]\nname = \"Desktop INI\"\nextensions = [\"ini\"]\nkind = \"normalize_eol\"\nstrip_trailing_whitespace = true\n",
            )
            .is_ok()
        );

        let state = AppState::with_store_and_data_dir(Box::new(MemoryStore::new()), &dir);
        assert!(
            state
                .formats()
                .descriptor_for_path("settings.ini")
                .is_some()
        );
        let out = state
            .formats()
            .convert("settings.ini", b"k = v   \r\n")
            .ok()
            .flatten();
        assert_eq!(out, Some(b"k = v\n".to_vec()));

        // Hot-reload via save_and_reload_formats_toml replaces `.ini` with `.arb` canonical JSON
        let updated_toml = "[[format]]\nname = \"ARB Canonical\"\nextensions = [\"arb\"]\nkind = \"canonical_json\"\ngrammar = \"json\"\nsort_keys = true\n";
        let res = state.save_and_reload_formats_toml(updated_toml);
        assert!(res.is_ok());
        assert!(
            state
                .formats()
                .descriptor_for_path("settings.ini")
                .is_none()
        );
        let arb_out = state
            .formats()
            .convert("intl_en.arb", br#"{"z":1,"a":2}"#)
            .ok()
            .flatten();
        assert_eq!(arb_out, Some(b"{\n  \"a\": 2,\n  \"z\": 1\n}\n".to_vec()));

        // Invalid TOML must reject cleanly without corrupting active registry
        assert!(state.save_and_reload_formats_toml("broken = 1\n").is_err());
        assert!(state.formats().descriptor_for_path("intl_en.arb").is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
