//! Session, workspace, and application settings persistence layer for AutoCompare.
//!
//! Provides schema-versioned serialization, deserialization, safe migrations,
//! and backend-agnostic [`SessionStore`] persistence over [`autocompare_store_api::StorageBackend`]
//! for:
//! - [`SessionDocument`] / [`SessionConfig`]: Multi-tab compare sessions with paths and options.
//! - [`WorkspaceDocument`] / [`WorkspaceConfig`]: Multi-session workspace definitions and window layout state.
//! - [`AppSettings`]: Global preferences including theme, keymap, and grammar preset.

#![forbid(unsafe_code)]

pub mod error;
pub mod event_log;
pub mod options;
pub mod session;
pub mod settings;
pub mod store;
pub mod workspace;

pub use error::SessionError;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Durably and atomically replaces `path` with `bytes`.
///
/// Writes a uniquely named sibling temp file (`create_new`, so concurrent writers
/// never share one), `fsync`s it, copies the existing file's permissions, renames
/// it over the target and (on Unix) `fsync`s the parent directory. A crash at any
/// point leaves either the old or the new content, never a torn file. If `path`
/// is a symlink, the link target is replaced and the link itself is preserved.
///
/// # Errors
///
/// Returns the underlying I/O error; the temp file is removed on failure.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let dir = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&tmp_path, meta.permissions())?;
        }
        std::fs::rename(&tmp_path, &target)?;
        #[cfg(unix)]
        if let Ok(d) = std::fs::File::open(&dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    result
}

/// [`write_file_atomic`] mapped into [`SessionError`].
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    write_file_atomic(path, bytes).map_err(SessionError::Io)
}
pub use event_log::{SessionEvent, SessionEventKind, SessionEventLog, SessionReplayState};
pub use options::{
    AudioCompareOptions, FolderCompareOptions, HexCompareOptions, MergeCompareOptions,
    PictureCompareOptions, SyncCompareOptions, TableCompareOptions, TextCompareOptions,
};
pub use session::{
    CURRENT_SESSION_SCHEMA_VERSION, SessionConfig, SessionDocument, SessionTab, migrate,
    migrate_session_config,
};
pub use settings::{
    AppSettings, CURRENT_SETTINGS_SCHEMA_VERSION, GrammarPreset, default_grammar_presets,
    migrate_settings,
};
pub use store::{
    LegacyMigrationReport, SessionStore, StoredSessionEntry, delete_session_in,
    has_legacy_json_artifacts, is_valid_record_id, kv_del_in, kv_get_in, kv_list_in, kv_put_in,
    list_sessions_in, load_event_log_in, load_session_in, load_settings_in, load_workspace_in,
    migrate_legacy_dir_into_store, migrate_legacy_roots_into_store, save_event_log_in,
    save_session_in, save_settings_in, save_workspace_in,
};
pub use workspace::{
    CURRENT_WORKSPACE_SCHEMA_VERSION, WindowLayout, WorkspaceConfig, WorkspaceDocument,
    migrate_workspace, migrate_workspace_config,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod atomic_write_tests {
    use super::write_file_atomic;

    #[test]
    fn replaces_content_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("ac-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doc.json");
        write_file_atomic(&path, b"one").unwrap();
        write_file_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_permissions_and_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ac-atomic-ln-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("script.sh");
        std::fs::write(&real, b"old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.join("link.sh");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write_file_atomic(&link, b"new").unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
