//! Compile-time [`autocompare_store_api::StorageBackend`] plugin backed by upstream [`redb`].
//!
//! Wraps [`redb::Database`] (`cberner/redb` MVCC copy-on-write B+trees) behind the
//! minimal 4-method [`StorageBackend`] socket:
//! - **Native Desktop / Server:** [`RedbStore::open_native`] opens or creates a `.redb` file.
//! - **Browser Wasm (Dedicated Worker):** [`RedbStore::open_opfs`] runs upstream `redb`
//!   directly over an Origin Private File System `FileSystemSyncAccessHandle` via
//!   [`redb::Builder::create_with_backend`] with `#![forbid(unsafe_code)]`.
//! - **In-Memory / Tests:** [`RedbStore::open_in_memory`] uses [`redb::backends::InMemoryBackend`].

#![forbid(unsafe_code)]

use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use autocompare_store_api::{
    Result as StoreResult, StorageBackend, StoreError, validate_table, validate_table_and_key,
};
pub use redb::{BackendError, StorageBackend as RedbStorageBackend};
use redb::{
    Builder, CommitError, Database, DatabaseError, ReadableDatabase, ReadableTable, StorageError,
    TableDefinition, TableError, TransactionError, backends::InMemoryBackend,
};

const fn table_def(name: &str) -> TableDefinition<'_, &'static str, &'static [u8]> {
    TableDefinition::new(name)
}

fn map_storage_err(err: StorageError) -> StoreError {
    match err {
        StorageError::Corrupted(msg) => StoreError::Corrupt(msg),
        StorageError::ValueTooLarge(size) => {
            StoreError::InvalidInput(format!("value size {size} exceeds redb 3 GiB limit"))
        }
        StorageError::Io(io_err)
            if matches!(
                io_err.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            StoreError::Corrupt(io_err.to_string())
        }
        StorageError::Io(io_err) => StoreError::Io(io_err.to_string()),
        StorageError::LockPoisoned(_) => StoreError::Poisoned,
        other => StoreError::Backend(other.to_string()),
    }
}

fn map_db_err(err: DatabaseError) -> StoreError {
    match err {
        DatabaseError::Storage(s) => map_storage_err(s),
        other => StoreError::Backend(other.to_string()),
    }
}

fn map_txn_err(err: TransactionError) -> StoreError {
    match err {
        TransactionError::Storage(s) => map_storage_err(s),
        other => StoreError::Backend(other.to_string()),
    }
}

fn map_table_err(err: TableError) -> StoreError {
    match err {
        TableError::Storage(s) => map_storage_err(s),
        other => StoreError::Backend(other.to_string()),
    }
}

fn map_commit_err(err: CommitError) -> StoreError {
    match err {
        CommitError::Storage(s) => map_storage_err(s),
        other => StoreError::Backend(other.to_string()),
    }
}

/// [`StorageBackend`] implementation backed by [`redb::Database`].
#[derive(Debug)]
pub struct RedbStore {
    db: Database,
}

impl RedbStore {
    /// Opens or creates a persistent `.redb` database file on the native filesystem.
    ///
    /// Parent directories are created automatically if missing.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if directory creation fails, the file is locked by
    /// another writer process, or the file fails `redb` integrity checks.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_native(path: impl AsRef<Path>) -> StoreResult<Self> {
        let db_path = path.as_ref();
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                StoreError::Io(format!("creating directory '{}': {e}", parent.display()))
            })?;
        }
        let mut builder = Builder::new();
        builder.set_check_integrity_on_open(true);
        let db = builder.create(db_path).map_err(map_db_err)?;
        Ok(Self { db })
    }

    /// Opens an ephemeral `RedbStore` backed by [`redb::backends::InMemoryBackend`].
    ///
    /// Exercises the exact same `redb` MVCC B+tree codepath in RAM as on disk.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if `redb` initialization fails.
    pub fn open_in_memory() -> StoreResult<Self> {
        Self::open_with_backend(InMemoryBackend::new())
    }

    /// Opens a persistent `RedbStore` inside a Browser Dedicated Web Worker over an
    /// Origin Private File System `FileSystemSyncAccessHandle`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if OPFS initialization or `redb` recovery fails.
    #[cfg(target_arch = "wasm32")]
    pub fn open_opfs(handle: web_sys::FileSystemSyncAccessHandle) -> StoreResult<Self> {
        Self::open_with_backend(opfs::OpfsBackend::new(handle))
    }

    /// Opens or creates a `RedbStore` over any custom [`redb::StorageBackend`].
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] on I/O failure or unrecoverable corruption.
    pub fn open_with_backend(backend: impl RedbStorageBackend) -> StoreResult<Self> {
        let mut builder = Builder::new();
        builder.set_check_integrity_on_open(true);
        let db = builder.create_with_backend(backend).map_err(map_db_err)?;
        Ok(Self { db })
    }

    /// Borrows the underlying [`redb::Database`] handle.
    #[must_use]
    pub const fn database(&self) -> &Database {
        &self.db
    }
}

impl StorageBackend for RedbStore {
    fn get(&self, table: &str, key: &str) -> StoreResult<Option<Vec<u8>>> {
        validate_table_and_key(table, key)?;
        let read_txn = self.db.begin_read().map_err(map_txn_err)?;
        let tbl = match read_txn.open_table(table_def(table)) {
            Ok(t) => t,
            Err(TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(err) => return Err(map_table_err(err)),
        };
        let guard_opt = tbl.get(key).map_err(map_storage_err)?;
        Ok(guard_opt.map(|g| g.value().to_vec()))
    }

    fn put(&self, table: &str, key: &str, value: &[u8]) -> StoreResult<()> {
        validate_table_and_key(table, key)?;
        let write_txn = self.db.begin_write().map_err(map_txn_err)?;
        {
            let mut tbl = write_txn
                .open_table(table_def(table))
                .map_err(map_table_err)?;
            tbl.insert(key, value).map_err(map_storage_err)?;
        }
        write_txn.commit().map_err(map_commit_err)?;
        Ok(())
    }

    fn del(&self, table: &str, key: &str) -> StoreResult<()> {
        validate_table_and_key(table, key)?;
        {
            let read_txn = self.db.begin_read().map_err(map_txn_err)?;
            match read_txn.open_table(table_def(table)) {
                Ok(tbl) => {
                    if tbl.get(key).map_err(map_storage_err)?.is_none() {
                        return Ok(());
                    }
                }
                Err(TableError::TableDoesNotExist(_)) => return Ok(()),
                Err(err) => return Err(map_table_err(err)),
            }
        }
        let write_txn = self.db.begin_write().map_err(map_txn_err)?;
        {
            let mut tbl = write_txn
                .open_table(table_def(table))
                .map_err(map_table_err)?;
            tbl.remove(key).map_err(map_storage_err)?;
        }
        write_txn.commit().map_err(map_commit_err)?;
        Ok(())
    }

    fn list(&self, table: &str) -> StoreResult<Vec<String>> {
        validate_table(table)?;
        let read_txn = self.db.begin_read().map_err(map_txn_err)?;
        let tbl = match read_txn.open_table(table_def(table)) {
            Ok(t) => t,
            Err(TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(err) => return Err(map_table_err(err)),
        };
        let iter = tbl.iter().map_err(map_storage_err)?;
        let mut keys = Vec::new();
        for item in iter {
            let (k_guard, _) = item.map_err(map_storage_err)?;
            keys.push(k_guard.value().to_string());
        }
        Ok(keys)
    }
}

#[cfg(target_arch = "wasm32")]
pub mod wasm_worker;

#[cfg(target_arch = "wasm32")]
mod opfs {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::atomic::{AtomicU64, Ordering};

    use redb::{BackendError, StorageBackend as RedbStorageBackend};
    use web_sys::{FileSystemReadWriteOptions, FileSystemSyncAccessHandle};

    static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        static HANDLES: RefCell<BTreeMap<u64, FileSystemSyncAccessHandle>> =
            const { RefCell::new(BTreeMap::new()) };
    }

    /// Safe-Rust `Send + Sync` OPFS backend implementing [`redb::StorageBackend`].
    ///
    /// Keeps the `!Send` JS `FileSystemSyncAccessHandle` inside the Dedicated
    /// Worker's `thread_local!` map keyed by an atomic `u64` ID so the crate
    /// compiles cleanly under `#![forbid(unsafe_code)]`.
    #[derive(Debug)]
    pub struct OpfsBackend {
        handle_id: u64,
    }

    impl OpfsBackend {
        pub fn new(handle: FileSystemSyncAccessHandle) -> Self {
            let id = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
            HANDLES.with(|map| {
                map.borrow_mut().insert(id, handle);
            });
            Self { handle_id: id }
        }

        fn with_handle<T>(
            &self,
            f: impl FnOnce(&FileSystemSyncAccessHandle) -> Result<T, BackendError>,
        ) -> Result<T, BackendError> {
            HANDLES.with(|map| {
                let borrow = map.borrow();
                let handle = borrow.get(&self.handle_id).ok_or_else(|| {
                    BackendError::Io(io::Error::other(
                        "OPFS SyncAccessHandle unavailable on current worker thread",
                    ))
                })?;
                f(handle)
            })
        }

        fn release_handle(&self) {
            HANDLES.with(|map| {
                if let Some(handle) = map.borrow_mut().remove(&self.handle_id) {
                    handle.close();
                }
            });
        }
    }

    impl Drop for OpfsBackend {
        fn drop(&mut self) {
            self.release_handle();
        }
    }

    fn js_backend_err(ctx: &str, val: wasm_bindgen::JsValue) -> BackendError {
        BackendError::Io(io::Error::other(format!("{ctx}: {val:?}")))
    }

    impl RedbStorageBackend for OpfsBackend {
        fn len(&self) -> Result<u64, BackendError> {
            self.with_handle(|h| {
                let size = h
                    .get_size()
                    .map_err(|e| js_backend_err("OPFS getSize", e))?;
                if !size.is_finite() || size < 0.0 {
                    return Err(BackendError::Io(io::Error::other(
                        "OPFS getSize returned invalid length",
                    )));
                }
                Ok(size as u64)
            })
        }

        fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
            self.with_handle(|h| {
                let opts = FileSystemReadWriteOptions::new();
                opts.set_at(offset as f64);
                let n = h
                    .read_with_u8_array_and_options(out, &opts)
                    .map_err(|e| js_backend_err("OPFS read", e))? as usize;
                if n != out.len() {
                    return Err(BackendError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("OPFS short read: expected {}, got {n}", out.len()),
                    )));
                }
                Ok(())
            })
        }

        fn set_len(&self, len: u64) -> Result<(), BackendError> {
            self.with_handle(|h| {
                let raw_cur = h
                    .get_size()
                    .map_err(|e| js_backend_err("OPFS getSize", e))?;
                let cur = if raw_cur.is_finite() && raw_cur >= 0.0 {
                    raw_cur as u64
                } else {
                    0
                };
                h.truncate_with_f64(len as f64)
                    .map_err(|e| js_backend_err("OPFS truncate", e))?;
                // W3C SyncAccessHandle.truncate zero-fills on most engines, but guarantee it explicitly
                if len > cur {
                    let gap = usize::try_from(len.saturating_sub(cur)).unwrap_or(0);
                    if gap > 0 {
                        let zeros = vec![0_u8; gap.min(65_536)];
                        let mut pos = cur;
                        while pos < len {
                            let chunk =
                                usize::try_from((len - pos).min(zeros.len() as u64)).unwrap_or(0);
                            if let Some(slice) = zeros.get(..chunk) {
                                let opts = FileSystemReadWriteOptions::new();
                                opts.set_at(pos as f64);
                                h.write_with_u8_array_and_options(slice, &opts)
                                    .map_err(|e| js_backend_err("OPFS zero-fill", e))?;
                            }
                            pos = pos.saturating_add(chunk as u64);
                        }
                    }
                }
                Ok(())
            })
        }

        fn sync_data(&self) -> Result<(), BackendError> {
            self.with_handle(|h| h.flush().map_err(|e| js_backend_err("OPFS flush", e)))
        }

        fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
            self.with_handle(|h| {
                let opts = FileSystemReadWriteOptions::new();
                opts.set_at(offset as f64);
                let written =
                    h.write_with_u8_array_and_options(data, &opts)
                        .map_err(|e| js_backend_err("OPFS write", e))? as usize;
                if written != data.len() {
                    return Err(BackendError::Io(io::Error::new(
                        io::ErrorKind::WriteZero,
                        format!("OPFS short write: expected {}, wrote {written}", data.len()),
                    )));
                }
                Ok(())
            })
        }

        fn close(&self) -> Result<(), BackendError> {
            self.release_handle();
            Ok(())
        }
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
    use autocompare_store_api::tables;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use tempfile::tempdir;

    /// Fault-injecting [`redb::StorageBackend`] backed by a shared byte vector.
    ///
    /// Supports toggling simulated `StorageFull` (`ENOSPC`) errors on writes/resizes
    /// and mutating raw persisted bytes between opens to verify crash/corruption handling.
    #[derive(Debug, Clone, Default)]
    struct FaultInjectingBackend {
        bytes: Arc<Mutex<Vec<u8>>>,
        fail_writes: Arc<AtomicBool>,
    }

    impl RedbStorageBackend for FaultInjectingBackend {
        fn len(&self) -> Result<u64, BackendError> {
            Ok(self.bytes.lock().expect("lock").len() as u64)
        }

        fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
            let buf = self.bytes.lock().expect("lock");
            let start = usize::try_from(offset).expect("offset");
            let end = start + out.len();
            if end > buf.len() {
                return Err(BackendError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read past EOF",
                )));
            }
            out.copy_from_slice(&buf[start..end]);
            Ok(())
        }

        fn set_len(&self, len: u64) -> Result<(), BackendError> {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(BackendError::Io(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "simulated disk full on set_len",
                )));
            }
            self.bytes
                .lock()
                .expect("lock")
                .resize(usize::try_from(len).expect("len"), 0);
            Ok(())
        }

        fn sync_data(&self) -> Result<(), BackendError> {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(BackendError::Io(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "simulated disk full on fsync",
                )));
            }
            Ok(())
        }

        fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(BackendError::Io(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "simulated disk full on write",
                )));
            }
            let mut buf = self.bytes.lock().expect("lock");
            let start = usize::try_from(offset).expect("offset");
            let end = start + data.len();
            if end > buf.len() {
                buf.resize(end, 0);
            }
            buf[start..end].copy_from_slice(data);
            Ok(())
        }
    }

    #[test]
    fn writes_authentic_redb_file_and_persists_across_reopen() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("nested").join("store.redb");

        {
            let store: Box<dyn StorageBackend> =
                Box::new(RedbStore::open_native(&db_path).expect("open native"));
            assert_eq!(store.get(tables::SESSIONS, "s1").expect("missing"), None);
            assert!(store.list(tables::SESSIONS).expect("empty list").is_empty());

            for i in (0..12_u32).rev() {
                store
                    .put(
                        tables::SESSIONS,
                        &format!("sess-{i:02}"),
                        format!("payload-{i}").as_bytes(),
                    )
                    .expect("put");
            }
            store
                .put(tables::SETTINGS, "app", br#"{"theme":"dark"}"#)
                .expect("put settings");
        }

        // Verify upstream redb 9-byte magic signature ([b'r', b'e', b'd', b'b', 0x1A, 0x0A, 0xA9, 0x0D, 0x0A])
        let raw_header = std::fs::read(&db_path).expect("read db file");
        assert_eq!(&raw_header[..9], b"redb\x1a\x0a\xa9\x0d\x0a");

        let reopened: Box<dyn StorageBackend> =
            Box::new(RedbStore::open_native(&db_path).expect("reopen native"));
        let keys = reopened.list(tables::SESSIONS).expect("list");
        assert_eq!(keys.len(), 12);
        assert_eq!(keys[0], "sess-00");
        assert_eq!(keys[11], "sess-11");
        assert_eq!(
            reopened.get(tables::SESSIONS, "sess-04").expect("get 4"),
            Some(b"payload-4".to_vec())
        );
        assert_eq!(
            reopened.get(tables::SETTINGS, "app").expect("get app"),
            Some(br#"{"theme":"dark"}"#.to_vec())
        );

        reopened.del(tables::SESSIONS, "sess-04").expect("del 4");
        reopened
            .del(tables::SESSIONS, "nonexistent")
            .expect("idempotent del on existing table");
        reopened
            .del(tables::WORKSPACES, "nonexistent")
            .expect("idempotent del on unopened table");
        assert_eq!(
            reopened.get(tables::SESSIONS, "sess-04").expect("gone"),
            None
        );
    }

    #[test]
    fn full_disk_write_failure_preserves_last_committed_snapshot() {
        let backing = FaultInjectingBackend::default();
        {
            let store = RedbStore::open_with_backend(backing.clone()).expect("open");
            store
                .put(tables::UI_PREFS, "keymap", b"vim")
                .expect("commit v1");

            // Trip simulated ENOSPC / disk-full fault mid-flight
            backing.fail_writes.store(true, Ordering::SeqCst);
            let err = store
                .put(tables::UI_PREFS, "keymap", b"emacs")
                .expect_err("must fail on full disk");
            assert!(
                matches!(err, StoreError::Io(_) | StoreError::Backend(_)),
                "unexpected error variant: {err:?}"
            );
        }

        // Clear fault and reopen: committed "vim" value must survive intact
        backing.fail_writes.store(false, Ordering::SeqCst);
        let reopened = RedbStore::open_with_backend(backing).expect("reopen after disk full");
        assert_eq!(
            reopened.get(tables::UI_PREFS, "keymap").expect("get"),
            Some(b"vim".to_vec())
        );
    }

    #[test]
    fn truncated_and_corrupted_files_return_corrupt_error_without_panicking() {
        let dir = tempdir().expect("tempdir");

        // 1. Truncated / garbage header
        let bad_header = dir.path().join("truncated.redb");
        std::fs::write(&bad_header, b"not-a-redb-file").expect("write garbage");
        let err = RedbStore::open_native(&bad_header).expect_err("must reject invalid magic");
        assert!(
            matches!(err, StoreError::Corrupt(_)),
            "expected Corrupt, got {err:?}"
        );

        // 2. Partial payload / B+tree region bit-rot corruption
        let rot_path = dir.path().join("bitrot.redb");
        let needle = vec![b'Z'; 8192];
        {
            let store = RedbStore::open_native(&rot_path).expect("open");
            store
                .put(tables::SESSIONS, "large-session", &needle)
                .expect("put large");
        }
        let mut bytes = std::fs::read(&rot_path).expect("read");
        // Corrupt the stored payload slice inside the data region while leaving magic intact
        let pos = bytes
            .windows(64)
            .position(|w| w.iter().all(|&b| b == b'Z'))
            .expect("locate payload window");
        for b in &mut bytes[pos..pos + 64] {
            *b ^= 0xFF;
        }
        std::fs::write(&rot_path, &bytes).expect("write corrupted payload");

        // Either open_native (check_integrity) or reading the corrupted page must surface an error cleanly
        match RedbStore::open_native(&rot_path) {
            Err(err) => assert!(
                matches!(err, StoreError::Corrupt(_) | StoreError::Backend(_)),
                "unexpected open error: {err:?}"
            ),
            Ok(store) => {
                let read_res = store.get(tables::SESSIONS, "large-session");
                assert!(
                    read_res.is_err(),
                    "corrupted payload page must fail checksum verification"
                );
            }
        }
    }

    #[test]
    fn in_memory_mvcc_concurrent_reads_and_writes_and_validation() {
        let store = Arc::new(RedbStore::open_in_memory().expect("in memory"));
        assert!(matches!(
            store.put("", "k", b"v"),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.put("t", "", b"v"),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.put("t\0bad", "k", b"v"),
            Err(StoreError::InvalidInput(_))
        ));

        let mut handles = Vec::new();
        for t_idx in 0..6_u32 {
            let shared: Arc<dyn StorageBackend> = Arc::clone(&store) as Arc<dyn StorageBackend>;
            handles.push(thread::spawn(move || {
                for k_idx in 0..10_u32 {
                    let key = format!("w{t_idx:02}-k{k_idx:02}");
                    shared
                        .put(tables::EPHEMERAL, &key, key.as_bytes())
                        .expect("concurrent put");
                    assert_eq!(
                        shared.get(tables::EPHEMERAL, &key).expect("concurrent get"),
                        Some(key.into_bytes())
                    );
                }
            }));
        }
        for h in handles {
            h.join().expect("join");
        }
        assert_eq!(store.list(tables::EPHEMERAL).expect("list all").len(), 60);
    }
}
