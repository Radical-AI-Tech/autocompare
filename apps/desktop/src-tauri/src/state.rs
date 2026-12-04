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
//! [`FormatPluginRegistry`]) injected once at startup. Command handlers never
//! know which concrete storage, VFS, or converter implementation crate is active.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use autocompare_comparator_api::ComparatorRegistry;
use autocompare_compare::default_comparator_registry;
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
/// [`GrammarRegistry`], [`VfsPluginRegistry`], [`FormatPluginRegistry`], and
/// in-memory comparison session map.
pub struct AppState {
    store: Arc<dyn StorageBackend>,
    comparators: ComparatorRegistry,
    grammars: GrammarRegistry,
    vfs: VfsPluginRegistry,
    formats: FormatPluginRegistry,
    sessions: Mutex<HashMap<SessionId, CachedSession>>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("cached_sessions", &self.len())
            .field("comparators", &self.comparators.len())
            .field("grammars", &self.grammars.len())
            .field("vfs_providers", &self.vfs.len())
            .field("formats", &self.formats.len())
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
        Self::with_registries(
            store,
            comparators,
            grammars,
            default_vfs_plugin_registry(),
            crate::load_default_desktop_format_registry(),
        )
    }

    /// Creates `AppState` auto-loading `autocompare.formats.toml` from `data_dir` (plus workspace/config).
    #[must_use]
    pub fn with_store_and_data_dir(
        store: Box<dyn StorageBackend>,
        data_dir: &std::path::Path,
    ) -> Self {
        Self::with_registries(
            store,
            default_comparator_registry(),
            default_grammar_registry(),
            default_vfs_plugin_registry(),
            crate::load_desktop_format_registry(data_dir),
        )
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
        Self {
            store: Arc::from(store),
            comparators,
            grammars,
            vfs,
            formats,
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

    /// Borrows the active [`FormatPluginRegistry`].
    #[must_use]
    pub const fn formats(&self) -> &FormatPluginRegistry {
        &self.formats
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
    fn app_state_auto_loads_formats_toml_from_data_dir() {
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
