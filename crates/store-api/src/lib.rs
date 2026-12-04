//! Compile-time storage plugin socket for AutoCompare.
//!
//! Defines the minimal, backend-agnostic [`StorageBackend`] trait along with
//! [`StoreError`], canonical logical table names ([`tables`]), and a zero-dependency
//! thread-safe [`MemoryStore`] suitable for unit tests, ephemeral session caches,
//! and minimal builds compiled with `--no-default-features`.
//!
//! Concrete persistent engines (such as `autocompare-store-redb`) implement
//! [`StorageBackend`] in separate crates and are injected once as
//! `Box<dyn StorageBackend>` at process startup (`main()` / server builder).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, RwLock};

/// Canonical logical table names shared across AutoCompare subsystems.
pub mod tables {
    /// Saved `SessionDocument` records keyed by session identifier.
    pub const SESSIONS: &str = "sessions";
    /// Global `AppSettings` record (stored under key `"app"`).
    pub const SETTINGS: &str = "settings";
    /// Multi-session `WorkspaceDocument` records keyed by workspace identifier.
    pub const WORKSPACES: &str = "workspaces";
    /// Append-only `SessionEventLog` streams (`.jsonl` bytes) keyed by session identifier.
    pub const EVENT_LOGS: &str = "event_logs";
    /// Persistent UI preferences (pinned sessions, file formats, VFS profiles, sidebar layout).
    pub const UI_PREFS: &str = "ui_prefs";
    /// Ephemeral window/tab-scoped session key-value entries.
    pub const EPHEMERAL: &str = "ephemeral";
}

/// Errors returned by [`StorageBackend`] implementations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// Table or key identifier was empty or contained invalid characters.
    InvalidInput(String),
    /// Underlying filesystem or transport I/O error.
    Io(String),
    /// Storage engine operational error (transaction, lock, or backend failure).
    Backend(String),
    /// Stored bytes or database structures failed integrity validation.
    Corrupt(String),
    /// Internal synchronization primitive was poisoned.
    Poisoned,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid store input: {msg}"),
            Self::Io(msg) => write!(f, "store I/O error: {msg}"),
            Self::Backend(msg) => write!(f, "store backend error: {msg}"),
            Self::Corrupt(msg) => write!(f, "corrupt store data: {msg}"),
            Self::Poisoned => write!(f, "store lock poisoned"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Specialized result alias for [`StorageBackend`] operations.
pub type Result<T> = std::result::Result<T, StoreError>;

/// Validates a logical table identifier.
///
/// Table names must be non-empty and must not contain NUL (`'\0'`) bytes.
///
/// # Errors
///
/// Returns [`StoreError::InvalidInput`] if `table` is empty or contains `'\0'`.
pub fn validate_table(table: &str) -> Result<()> {
    if table.is_empty() {
        return Err(StoreError::InvalidInput(
            "table name must not be empty".to_string(),
        ));
    }
    if table.contains('\0') {
        return Err(StoreError::InvalidInput(
            "table name must not contain NUL bytes".to_string(),
        ));
    }
    Ok(())
}

/// Validates both logical table and key identifiers.
///
/// Neither `table` nor `key` may be empty or contain NUL (`'\0'`) bytes.
///
/// # Errors
///
/// Returns [`StoreError::InvalidInput`] if `table` or `key` is invalid.
pub fn validate_table_and_key(table: &str, key: &str) -> Result<()> {
    validate_table(table)?;
    if key.is_empty() {
        return Err(StoreError::InvalidInput(
            "key must not be empty".to_string(),
        ));
    }
    if key.contains('\0') {
        return Err(StoreError::InvalidInput(
            "key must not contain NUL bytes".to_string(),
        ));
    }
    Ok(())
}

/// Compile-time storage plugin interface.
///
/// Implementations provide atomic key-value persistence partitioned by logical
/// `table` namespaces. Keys within a table are returned in deterministic
/// lexicographical order by [`StorageBackend::list`].
pub trait StorageBackend: Send + Sync {
    /// Fetches the raw byte payload stored under `(table, key)`, or `Ok(None)` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if identifiers are invalid or the backend fails.
    fn get(&self, table: &str, key: &str) -> Result<Option<Vec<u8>>>;

    /// Inserts or overwrites `value` under `(table, key)`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if identifiers are invalid or the commit fails.
    fn put(&self, table: &str, key: &str, value: &[u8]) -> Result<()>;

    /// Removes `(table, key)` if present. Deleting an absent key is a no-op (`Ok(())`).
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if identifiers are invalid or the commit fails.
    fn del(&self, table: &str, key: &str) -> Result<()>;

    /// Lists all keys currently stored in `table` in ascending lexicographical order.
    ///
    /// A table that has never been written to returns `Ok(Vec::new())`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if `table` is invalid or reading fails.
    fn list(&self, table: &str) -> Result<Vec<String>>;
}

impl<T: StorageBackend + ?Sized> StorageBackend for &T {
    fn get(&self, table: &str, key: &str) -> Result<Option<Vec<u8>>> {
        (**self).get(table, key)
    }

    fn put(&self, table: &str, key: &str, value: &[u8]) -> Result<()> {
        (**self).put(table, key, value)
    }

    fn del(&self, table: &str, key: &str) -> Result<()> {
        (**self).del(table, key)
    }

    fn list(&self, table: &str) -> Result<Vec<String>> {
        (**self).list(table)
    }
}

impl<T: StorageBackend + ?Sized> StorageBackend for Box<T> {
    fn get(&self, table: &str, key: &str) -> Result<Option<Vec<u8>>> {
        (**self).get(table, key)
    }

    fn put(&self, table: &str, key: &str, value: &[u8]) -> Result<()> {
        (**self).put(table, key, value)
    }

    fn del(&self, table: &str, key: &str) -> Result<()> {
        (**self).del(table, key)
    }

    fn list(&self, table: &str) -> Result<Vec<String>> {
        (**self).list(table)
    }
}

impl<T: StorageBackend + ?Sized> StorageBackend for Arc<T> {
    fn get(&self, table: &str, key: &str) -> Result<Option<Vec<u8>>> {
        (**self).get(table, key)
    }

    fn put(&self, table: &str, key: &str, value: &[u8]) -> Result<()> {
        (**self).put(table, key, value)
    }

    fn del(&self, table: &str, key: &str) -> Result<()> {
        (**self).del(table, key)
    }

    fn list(&self, table: &str) -> Result<Vec<String>> {
        (**self).list(table)
    }
}

type TableMap = BTreeMap<String, BTreeMap<String, Vec<u8>>>;

/// Zero-dependency, thread-safe in-memory [`StorageBackend`].
///
/// Backed by nested `BTreeMap`s behind an `RwLock` so [`StorageBackend::list`]
/// preserves exact lexicographical key ordering identical to B+tree disk stores.
#[derive(Debug, Default)]
pub struct MemoryStore {
    inner: RwLock<TableMap>,
}

impl MemoryStore {
    /// Creates an empty in-memory store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Exports a point-in-time clone of all tables and key-value pairs.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Poisoned`] if the internal lock is poisoned.
    pub fn snapshot(&self) -> Result<TableMap> {
        let guard = self.inner.read().map_err(|_| StoreError::Poisoned)?;
        Ok(guard.clone())
    }

    /// Restores a [`MemoryStore`] from a previously captured [`MemoryStore::snapshot`].
    #[must_use]
    pub fn from_snapshot(data: TableMap) -> Self {
        Self {
            inner: RwLock::new(data),
        }
    }
}

impl StorageBackend for MemoryStore {
    fn get(&self, table: &str, key: &str) -> Result<Option<Vec<u8>>> {
        validate_table_and_key(table, key)?;
        let guard = self.inner.read().map_err(|_| StoreError::Poisoned)?;
        Ok(guard.get(table).and_then(|t| t.get(key)).cloned())
    }

    fn put(&self, table: &str, key: &str, value: &[u8]) -> Result<()> {
        validate_table_and_key(table, key)?;
        let mut guard = self.inner.write().map_err(|_| StoreError::Poisoned)?;
        guard
            .entry(table.to_string())
            .or_default()
            .insert(key.to_string(), value.to_vec());
        Ok(())
    }

    fn del(&self, table: &str, key: &str) -> Result<()> {
        validate_table_and_key(table, key)?;
        let mut guard = self.inner.write().map_err(|_| StoreError::Poisoned)?;
        if let Some(tbl) = guard.get_mut(table) {
            tbl.remove(key);
        }
        Ok(())
    }

    fn list(&self, table: &str) -> Result<Vec<String>> {
        validate_table(table)?;
        let guard = self.inner.read().map_err(|_| StoreError::Poisoned)?;
        Ok(guard
            .get(table)
            .map(|tbl| tbl.keys().cloned().collect())
            .unwrap_or_default())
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
    use std::thread;

    #[test]
    fn crud_table_isolation_and_sorted_listing() {
        let store: Box<dyn StorageBackend> = Box::new(MemoryStore::new());
        assert_eq!(
            store.list(tables::SESSIONS).expect("empty list"),
            Vec::<String>::new()
        );
        assert_eq!(
            store.get(tables::SESSIONS, "missing").expect("get missing"),
            None
        );

        store.put(tables::SESSIONS, "b-key", b"two").expect("put b");
        store.put(tables::SESSIONS, "a-key", b"one").expect("put a");
        store
            .put(tables::SETTINGS, "a-key", b"other-table")
            .expect("put settings");

        assert_eq!(
            store.list(tables::SESSIONS).expect("list sessions"),
            vec!["a-key".to_string(), "b-key".to_string()]
        );
        assert_eq!(
            store.get(tables::SESSIONS, "a-key").expect("get a"),
            Some(b"one".to_vec())
        );
        assert_eq!(
            store
                .get(tables::SETTINGS, "a-key")
                .expect("get settings a"),
            Some(b"other-table".to_vec())
        );

        // Overwrite and idempotent delete
        store
            .put(tables::SESSIONS, "a-key", b"updated")
            .expect("overwrite");
        assert_eq!(
            store.get(tables::SESSIONS, "a-key").expect("get updated"),
            Some(b"updated".to_vec())
        );
        store.del(tables::SESSIONS, "a-key").expect("del existing");
        store
            .del(tables::SESSIONS, "a-key")
            .expect("del idempotent");
        assert_eq!(
            store.get(tables::SESSIONS, "a-key").expect("get deleted"),
            None
        );
        assert_eq!(
            store.list(tables::SESSIONS).expect("list remaining"),
            vec!["b-key".to_string()]
        );
    }

    #[test]
    fn rejects_empty_and_nul_identifiers() {
        let store = MemoryStore::new();
        assert!(matches!(
            store.get("", "k"),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.get("t", ""),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.put("bad\0table", "k", b"x"),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.put("t", "bad\0key", b"x"),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(store.list(""), Err(StoreError::InvalidInput(_))));
    }

    #[test]
    fn concurrent_arc_dyn_access() {
        let shared: Arc<dyn StorageBackend> = Arc::new(MemoryStore::new());
        let mut handles = Vec::new();
        for i in 0..8_u32 {
            let s = Arc::clone(&shared);
            handles.push(thread::spawn(move || {
                let key = format!("k-{i:02}");
                s.put(tables::EPHEMERAL, &key, key.as_bytes()).expect("put");
                assert_eq!(
                    s.get(tables::EPHEMERAL, &key).expect("get"),
                    Some(key.into_bytes())
                );
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
        assert_eq!(shared.list(tables::EPHEMERAL).expect("list").len(), 8);
    }
}
