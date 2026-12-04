//! Core Virtual File System (`Vfs`) traits re-exported from [`autocompare_vfs_api`],
//! plus [`FakeRemoteFs`] for headless remote connection testing.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Cursor, Read};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use crc32fast::Hasher;

pub use autocompare_vfs_api::{
    RemoteConnectionState, RemoteEndpoint, RemoteKind, RemoteVfs, Vfs, VfsEntry, VfsMeta,
    WalkOptions,
};

use crate::error::VfsError;
use crate::path::VfsPath;

#[derive(Debug)]
struct FakeRemoteStorage {
    state: RemoteConnectionState,
    files: BTreeMap<VfsPath, (VfsMeta, Vec<u8>)>,
    dirs: BTreeSet<VfsPath>,
}

/// An in-memory fake remote filesystem implementing [`Vfs`] and [`RemoteVfs`]
/// for headless unit testing of SFTP and WebDAV profiles without network access.
#[derive(Debug, Clone)]
pub struct FakeRemoteFs {
    endpoint: RemoteEndpoint,
    storage: Arc<RwLock<FakeRemoteStorage>>,
}

impl FakeRemoteFs {
    /// Creates a new in-memory fake remote filesystem starting in the connected state.
    #[must_use]
    pub fn new(endpoint: RemoteEndpoint) -> Self {
        let mut dirs = BTreeSet::new();
        dirs.insert(VfsPath::root());
        let storage = FakeRemoteStorage {
            state: RemoteConnectionState::Connected,
            files: BTreeMap::new(),
            dirs,
        };
        Self {
            endpoint,
            storage: Arc::new(RwLock::new(storage)),
        }
    }

    /// Simulates a network disconnect event.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if lock acquisition fails.
    pub fn simulate_disconnect(&self) -> Result<(), VfsError> {
        let mut storage = self
            .storage
            .write()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;
        storage.state = RemoteConnectionState::Disconnected;
        Ok(())
    }

    /// Simulates a network reconnection event.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if lock acquisition fails.
    pub fn simulate_reconnect(&self) -> Result<(), VfsError> {
        let mut storage = self
            .storage
            .write()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;
        storage.state = RemoteConnectionState::Connected;
        Ok(())
    }

    /// Creates a directory on the fake remote filesystem.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if disconnected or lock poisoned.
    pub fn create_dir_all(&self, path: &VfsPath) -> Result<(), VfsError> {
        let mut storage = self
            .storage
            .write()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;
        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        let mut curr = Some(path.clone());
        while let Some(dir) = curr {
            storage.dirs.insert(dir.clone());
            curr = dir.parent();
        }
        Ok(())
    }
}

impl Vfs for FakeRemoteFs {
    fn list_dir(&self, path: &VfsPath) -> Result<Vec<VfsEntry>, VfsError> {
        let storage = self
            .storage
            .read()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;

        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        if !storage.dirs.contains(path) {
            if storage.files.contains_key(path) {
                return Err(VfsError::NotADirectory(path.clone()));
            }
            return Err(VfsError::NotFound(path.clone()));
        }

        let mut entries = Vec::new();

        for dir in &storage.dirs {
            if dir.is_root() {
                continue;
            }
            if let Some(parent) = dir.parent()
                && parent == *path
            {
                entries.push(VfsEntry::new(dir.clone(), VfsMeta::directory(None)));
            }
        }

        for (file_path, (meta, _)) in &storage.files {
            if let Some(parent) = file_path.parent()
                && parent == *path
            {
                entries.push(VfsEntry::new(file_path.clone(), meta.clone()));
            }
        }

        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn stat(&self, path: &VfsPath) -> Result<VfsMeta, VfsError> {
        let storage = self
            .storage
            .read()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;

        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        if path.is_root() || storage.dirs.contains(path) {
            return Ok(VfsMeta::directory(None));
        }

        if let Some((meta, _)) = storage.files.get(path) {
            return Ok(meta.clone());
        }

        Err(VfsError::NotFound(path.clone()))
    }

    fn read_stream(
        &self,
        path: &VfsPath,
        max_bytes: u64,
    ) -> Result<Box<dyn Read + Send>, VfsError> {
        let storage = self
            .storage
            .read()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;

        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        if path.is_root() || storage.dirs.contains(path) {
            return Err(VfsError::NotAFile(path.clone()));
        }

        let (meta, bytes) = storage
            .files
            .get(path)
            .ok_or_else(|| VfsError::NotFound(path.clone()))?;

        if meta.len > max_bytes {
            return Err(VfsError::FileTooLarge {
                path: path.clone(),
                max_bytes,
                actual: meta.len,
            });
        }

        Ok(Box::new(Cursor::new(bytes.clone())))
    }

    fn write_atomic(&self, path: &VfsPath, bytes: &[u8]) -> Result<(), VfsError> {
        let mut storage = self
            .storage
            .write()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;

        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        if path.is_root() || storage.dirs.contains(path) {
            return Err(VfsError::NotAFile(path.clone()));
        }

        let mut curr = path.parent();
        while let Some(parent) = curr {
            storage.dirs.insert(parent.clone());
            curr = parent.parent();
        }

        let mut hasher = Hasher::new();
        hasher.update(bytes);
        let crc = hasher.finalize();

        let meta = VfsMeta::file(bytes.len() as u64, Some(SystemTime::now()), Some(crc));
        storage.files.insert(path.clone(), (meta, bytes.to_vec()));
        Ok(())
    }

    fn delete(&self, path: &VfsPath) -> Result<(), VfsError> {
        let mut storage = self
            .storage
            .write()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;

        if storage.state != RemoteConnectionState::Connected {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )));
        }

        if path.is_root() {
            return Err(VfsError::PermissionDenied(path.clone()));
        }

        let file_removed = storage.files.remove(path).is_some();
        let dir_removed = storage.dirs.remove(path);

        if !file_removed && !dir_removed {
            return Err(VfsError::NotFound(path.clone()));
        }

        Ok(())
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

impl RemoteVfs for FakeRemoteFs {
    fn protocol(&self) -> RemoteKind {
        self.endpoint.kind
    }

    fn endpoint(&self) -> &RemoteEndpoint {
        &self.endpoint
    }

    fn connection_state(&self) -> RemoteConnectionState {
        self.storage
            .read()
            .map(|s| s.state)
            .unwrap_or(RemoteConnectionState::Disconnected)
    }

    fn disconnect(&mut self) -> Result<(), VfsError> {
        self.simulate_disconnect()
    }

    fn reconnect(&mut self) -> Result<(), VfsError> {
        self.simulate_reconnect()
    }

    fn ping(&self) -> Result<Duration, VfsError> {
        let storage = self
            .storage
            .read()
            .map_err(|_| VfsError::Io(io::Error::other("remote storage lock poisoned")))?;
        if storage.state == RemoteConnectionState::Connected {
            Ok(Duration::from_millis(1))
        } else {
            Err(VfsError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "remote host is disconnected",
            )))
        }
    }
}
