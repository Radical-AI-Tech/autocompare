//! Zero-dependency Virtual File System (`Vfs`) trait and URI provider plugin socket.
//!
//! `autocompare-vfs-api` sits at Layer 0 alongside `store-api`, `comparator-api`,
//! `grammar-api`, and `format-api`. Concrete filesystem crates (`autocompare-vfs`
//! for local disk, `.zip`, `.tar.gz`, `.bcss`, or external SFTP/WebDAV/cloud
//! crates) implement [`Vfs`] and [`VfsPlugin`] and register into [`VfsPluginRegistry`]
//! at startup without dynamic `.so`/`.dylib` loading.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Convenience result alias for VFS operations.
pub type Result<T> = std::result::Result<T, VfsError>;

/// Errors that can occur during VFS operations.
#[derive(Debug)]
pub enum VfsError {
    /// Target path was not found.
    NotFound(VfsPath),
    /// Permission denied for operation on target path.
    PermissionDenied(VfsPath),
    /// Target path already exists.
    AlreadyExists(VfsPath),
    /// Filesystem or archive is read-only.
    ReadOnly,
    /// Expected a directory, but target path is not a directory.
    NotADirectory(VfsPath),
    /// Expected a file, but target path is not a file.
    NotAFile(VfsPath),
    /// Virtual path or plugin descriptor is malformed or invalid.
    InvalidPath(String),
    /// Symlink cycle or loop was detected during traversal.
    SymlinkCycle(VfsPath),
    /// Symlink or path traversal escaped the root directory boundary.
    TraversalEscape(VfsPath),
    /// File size exceeded the requested maximum byte budget.
    FileTooLarge {
        /// Path to the oversized file.
        path: VfsPath,
        /// Maximum allowed bytes.
        max_bytes: u64,
        /// Actual file size observed.
        actual: u64,
    },
    /// Archive payload or metadata is corrupted.
    CorruptedArchive(String),
    /// Archive, scheme, or file format is unsupported.
    UnsupportedFormat(String),
    /// Snapshot schema version is incompatible with current version.
    SchemaVersionMismatch {
        /// Expected schema version.
        expected: u32,
        /// Observed schema version in payload.
        found: u32,
    },
    /// Underlying I/O error.
    Io(io::Error),
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(path) => write!(f, "path not found: {path}"),
            Self::PermissionDenied(path) => write!(f, "permission denied: {path}"),
            Self::AlreadyExists(path) => write!(f, "path already exists: {path}"),
            Self::ReadOnly => write!(f, "filesystem is read-only"),
            Self::NotADirectory(path) => write!(f, "not a directory: {path}"),
            Self::NotAFile(path) => write!(f, "not a file: {path}"),
            Self::InvalidPath(msg) => write!(f, "invalid path: {msg}"),
            Self::SymlinkCycle(path) => write!(f, "symlink cycle detected at: {path}"),
            Self::TraversalEscape(path) => {
                write!(f, "traversal escaping root directory detected at: {path}")
            }
            Self::FileTooLarge {
                path,
                max_bytes,
                actual,
            } => {
                write!(
                    f,
                    "file too large at {path}: size {actual} bytes exceeds limit of {max_bytes} bytes"
                )
            }
            Self::CorruptedArchive(msg) => write!(f, "corrupted archive: {msg}"),
            Self::UnsupportedFormat(msg) => write!(f, "unsupported format: {msg}"),
            Self::SchemaVersionMismatch { expected, found } => {
                write!(
                    f,
                    "schema version mismatch: expected version {expected}, found {found}"
                )
            }
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for VfsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for VfsError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// A normalized, relative, forward-slash separated virtual path.
///
/// An empty path `""` represents the root of the virtual filesystem.
/// A path never contains leading or trailing slashes, empty segments,
/// dot segments (`.`), or parent traversal segments (`..`).
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VfsPath(String);

impl VfsPath {
    /// Creates a path representing the VFS root.
    #[must_use]
    pub const fn root() -> Self {
        Self(String::new())
    }

    /// Normalizes and parses a string slice into a [`VfsPath`].
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the path contains null bytes,
    /// parent-traversal components (`..`), or colons (`:`, e.g. Windows
    /// drive-relative prefixes like `C:foo`).
    pub fn new(raw: impl AsRef<str>) -> Result<Self> {
        let s = raw.as_ref();
        if s.contains('\0') {
            return Err(VfsError::InvalidPath("path contains null byte".to_string()));
        }

        let mut parts = Vec::new();
        let normalized = s.replace('\\', "/");
        for component in normalized.split('/') {
            let trimmed = component.trim();
            if trimmed.is_empty() || trimmed == "." {
                continue;
            }
            if trimmed == ".." {
                return Err(VfsError::InvalidPath(
                    "parent directory traversal '..' forbidden in VfsPath".to_string(),
                ));
            }
            if trimmed.contains(':') {
                return Err(VfsError::InvalidPath(
                    "colon ':' forbidden in VfsPath component".to_string(),
                ));
            }
            parts.push(trimmed.to_string());
        }

        Ok(Self(parts.join("/")))
    }

    /// Creates a [`VfsPath`] from a local filesystem path relative to a base directory.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if relative path resolution fails or
    /// contains invalid components.
    pub fn from_relative_path(path: &Path) -> Result<Self> {
        let str_rep = path
            .to_str()
            .ok_or_else(|| VfsError::InvalidPath("non-UTF8 path".to_string()))?;
        Self::new(str_rep)
    }

    /// Returns `true` if this path refers to the root of the virtual filesystem.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns `true` if this path is empty (refers to root).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.is_root()
    }

    /// Returns the normalized path as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the immediate parent path, or `None` if this path is already root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }

        match self.0.rfind('/') {
            Some(idx) => {
                let parent_slice = self.0.get(..idx).unwrap_or("");
                Some(Self(parent_slice.to_string()))
            }
            None => Some(Self::root()),
        }
    }

    /// Returns the final file or directory name component of the path.
    #[must_use]
    pub fn file_name(&self) -> Option<&str> {
        if self.is_root() {
            return None;
        }

        match self.0.rfind('/') {
            Some(idx) => {
                let start = idx.saturating_add(1);
                self.0.get(start..)
            }
            None => Some(&self.0),
        }
    }

    /// Returns the extension of the file, if present.
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        let name = self.file_name()?;
        let dot_idx = name.rfind('.')?;
        if dot_idx == 0 {
            return None;
        }
        let ext_start = dot_idx.saturating_add(1);
        name.get(ext_start..)
    }

    /// Returns `true` if this path has the given file extension (case-insensitive).
    #[must_use]
    pub fn has_extension(&self, ext: &str) -> bool {
        self.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext.trim_start_matches('.')))
    }

    /// Returns a new path with the file name replaced.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if this path is root or the new file name is invalid.
    pub fn with_file_name(&self, name: &str) -> Result<Self> {
        if self.is_root() {
            return Err(VfsError::InvalidPath(
                "cannot set file name on root path".to_string(),
            ));
        }
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
            || name.contains(':')
            || name == ".."
            || name == "."
        {
            return Err(VfsError::InvalidPath(format!("invalid file name: {name}")));
        }
        match self.parent() {
            Some(parent) if !parent.is_root() => parent.join(name),
            _ => Self::new(name),
        }
    }

    /// Returns the stem of the file (name without extension).
    #[must_use]
    pub fn file_stem(&self) -> Option<&str> {
        let name = self.file_name()?;
        match name.rfind('.') {
            Some(dot_idx) if dot_idx > 0 => name.get(..dot_idx),
            _ => Some(name),
        }
    }

    /// Strips the given base prefix from this path, returning the relative child path.
    #[must_use]
    pub fn strip_prefix(&self, base: &Self) -> Option<Self> {
        if base.is_root() {
            return Some(self.clone());
        }
        if self == base {
            return Some(Self::root());
        }

        let base_len = base.0.len();
        let remainder = self.0.get(base_len..)?;
        let trimmed = remainder.strip_prefix('/')?;
        Self::new(trimmed).ok()
    }

    /// Returns `true` if this path starts with the given base path.
    #[must_use]
    pub fn starts_with(&self, base: &Self) -> bool {
        if base.is_root() {
            return true;
        }
        if self == base {
            return true;
        }
        if let Some(remainder) = self.0.get(base.0.len()..) {
            remainder.starts_with('/')
        } else {
            false
        }
    }

    /// Returns `true` if this path string ends with the given suffix.
    #[must_use]
    pub fn ends_with(&self, suffix: &str) -> bool {
        self.0.ends_with(suffix)
    }

    /// Returns a new path with the given extension replaced or appended.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if this path is root.
    pub fn with_extension(&self, ext: &str) -> Result<Self> {
        if self.is_root() {
            return Err(VfsError::InvalidPath(
                "cannot set extension on root path".to_string(),
            ));
        }

        let stem = self
            .file_stem()
            .ok_or_else(|| VfsError::InvalidPath("missing file stem".to_string()))?;

        let new_file_name = if ext.is_empty() {
            stem.to_string()
        } else {
            format!("{stem}.{ext}")
        };

        match self.parent() {
            Some(parent) if !parent.is_root() => parent.join(&new_file_name),
            _ => Self::new(&new_file_name),
        }
    }

    /// Joins a child path to this path, validating the resulting path.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the child contains traversal components.
    pub fn join(&self, child: &str) -> Result<Self> {
        let child_path = Self::new(child)?;
        if child_path.is_root() {
            return Ok(self.clone());
        }
        if self.is_root() {
            return Ok(child_path);
        }

        let mut combined = String::with_capacity(self.0.len() + 1 + child_path.0.len());
        combined.push_str(&self.0);
        combined.push('/');
        combined.push_str(&child_path.0);
        Ok(Self(combined))
    }

    /// Returns the directory depth (root has depth 0).
    #[must_use]
    pub fn depth(&self) -> usize {
        if self.is_root() {
            0
        } else {
            self.0.split('/').count()
        }
    }

    /// Returns an iterator over each path component.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|s| !s.is_empty())
    }

    /// Converts this virtual path to a [`PathBuf`] under a base physical directory.
    #[must_use]
    pub fn to_physical_path(&self, base_dir: &Path) -> PathBuf {
        let mut result = base_dir.to_path_buf();
        for component in self.components() {
            result.push(component);
        }
        result
    }

    /// Returns an iterator yielding this path and each of its ancestors up to root.
    #[must_use]
    pub fn ancestors(&self) -> VfsPathAncestors {
        VfsPathAncestors {
            current: Some(self.clone()),
        }
    }
}

/// An iterator over [`VfsPath`] and its ancestors up to root.
#[derive(Debug, Clone)]
pub struct VfsPathAncestors {
    current: Option<VfsPath>,
}

impl Iterator for VfsPathAncestors {
    type Item = VfsPath;

    fn next(&mut self) -> Option<Self::Item> {
        let curr = self.current.take()?;
        if !curr.is_root() {
            self.current = curr.parent();
        }
        Some(curr)
    }
}

impl fmt::Display for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            write!(f, "/")
        } else {
            write!(f, "{}", self.0)
        }
    }
}

impl fmt::Debug for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VfsPath(\"{self}\")")
    }
}

impl AsRef<str> for VfsPath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::str::FromStr for VfsPath {
    type Err = VfsError;

    fn from_str(s: &str) -> Result<Self> {
        Self::new(s)
    }
}

/// Metadata describing a node in the virtual filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsMeta {
    /// True if the target is a directory.
    pub is_dir: bool,
    /// True if the target is a regular file.
    pub is_file: bool,
    /// True if the target is a symbolic link.
    pub is_symlink: bool,
    /// File size in bytes (0 for directories).
    pub len: u64,
    /// Modification time, when available from the underlying storage.
    pub modified: Option<SystemTime>,
    /// True if write or delete operations on this node are forbidden.
    pub readonly: bool,
    /// Optional pre-computed 32-bit CRC checksum.
    pub crc32: Option<u32>,
}

impl VfsMeta {
    /// Creates directory metadata.
    #[must_use]
    pub const fn directory(modified: Option<SystemTime>) -> Self {
        Self {
            is_dir: true,
            is_file: false,
            is_symlink: false,
            len: 0,
            modified,
            readonly: false,
            crc32: None,
        }
    }

    /// Creates regular file metadata.
    #[must_use]
    pub const fn file(len: u64, modified: Option<SystemTime>, crc32: Option<u32>) -> Self {
        Self {
            is_dir: false,
            is_file: true,
            is_symlink: false,
            len,
            modified,
            readonly: false,
            crc32,
        }
    }

    /// Creates symbolic link metadata.
    #[must_use]
    pub const fn symlink(modified: Option<SystemTime>) -> Self {
        Self {
            is_dir: false,
            is_file: false,
            is_symlink: true,
            len: 0,
            modified,
            readonly: false,
            crc32: None,
        }
    }
}

/// A directory entry describing a child item in the virtual filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsEntry {
    /// Virtual path of the entry.
    pub path: VfsPath,
    /// Base name of the file or directory.
    pub name: String,
    /// Metadata associated with the entry.
    pub meta: VfsMeta,
}

impl VfsEntry {
    /// Creates a new directory entry.
    #[must_use]
    pub fn new(path: VfsPath, meta: VfsMeta) -> Self {
        let name = path
            .file_name()
            .map(ToString::to_string)
            .unwrap_or_else(|| "/".to_string());
        Self { path, name, meta }
    }
}

/// Options governing directory traversal and walk behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkOptions {
    /// Whether to follow directory symlinks (default: false).
    pub follow_symlinks: bool,
    /// Maximum recursive depth (0 = root only; None = unbounded).
    pub max_depth: Option<usize>,
    /// Whether to return [`VfsError::SymlinkCycle`] when a cycle is encountered.
    pub refuse_cycles: bool,
    /// Whether to return [`VfsError::TraversalEscape`] when a symlink escapes root.
    pub refuse_traversal_escape: bool,
}

impl Default for WalkOptions {
    fn default() -> Self {
        Self::standard()
    }
}

impl WalkOptions {
    /// Standard traversal options without symlink resolution and unbounded depth.
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            follow_symlinks: false,
            max_depth: None,
            refuse_cycles: true,
            refuse_traversal_escape: true,
        }
    }

    /// Unbounded traversal (alias for `standard`).
    #[must_use]
    pub const fn unbounded() -> Self {
        Self::standard()
    }

    /// Shallow traversal (max depth 1, only immediate children).
    #[must_use]
    pub const fn shallow() -> Self {
        Self {
            follow_symlinks: false,
            max_depth: Some(1),
            refuse_cycles: true,
            refuse_traversal_escape: true,
        }
    }

    /// Bounded traversal up to `max_depth`.
    #[must_use]
    pub const fn bounded(max_depth: usize) -> Self {
        Self {
            follow_symlinks: false,
            max_depth: Some(max_depth),
            refuse_cycles: true,
            refuse_traversal_escape: true,
        }
    }

    /// Sets whether to follow directory symlinks.
    #[must_use]
    pub const fn with_follow_symlinks(mut self, follow: bool) -> Self {
        self.follow_symlinks = follow;
        self
    }

    /// Sets the maximum recursive walk depth.
    #[must_use]
    pub const fn with_max_depth(mut self, depth: Option<usize>) -> Self {
        self.max_depth = depth;
        self
    }

    /// Sets whether to refuse symlink cycles with [`VfsError::SymlinkCycle`].
    #[must_use]
    pub const fn with_refuse_cycles(mut self, refuse: bool) -> Self {
        self.refuse_cycles = refuse;
        self
    }

    /// Sets whether to refuse symlinks escaping root with [`VfsError::TraversalEscape`].
    #[must_use]
    pub const fn with_refuse_traversal_escape(mut self, refuse: bool) -> Self {
        self.refuse_traversal_escape = refuse;
        self
    }
}

/// Core abstraction for virtual filesystems, archive readers, and snapshots.
pub trait Vfs: Send + Sync {
    /// Lists all immediate children of the given directory.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::NotFound`] if the path does not exist, or
    /// [`VfsError::NotADirectory`] if the path is a regular file.
    fn list_dir(&self, path: &VfsPath) -> Result<Vec<VfsEntry>>;

    /// Returns metadata for the given virtual path.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::NotFound`] if the path does not exist.
    fn stat(&self, path: &VfsPath) -> Result<VfsMeta>;

    /// Opens a readable byte stream for the file at `path`, bounded by `max_bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::NotFound`] if missing, [`VfsError::NotAFile`] if a directory,
    /// or [`VfsError::FileTooLarge`] if file length exceeds `max_bytes`.
    fn read_stream(&self, path: &VfsPath, max_bytes: u64) -> Result<Box<dyn Read + Send>>;

    /// Writes data to `path` atomically.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::ReadOnly`] on archives or read-only stores.
    fn write_atomic(&self, path: &VfsPath, bytes: &[u8]) -> Result<()>;

    /// Deletes the file or directory at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::ReadOnly`] on archives or read-only stores.
    fn delete(&self, path: &VfsPath) -> Result<()>;

    /// Returns `true` if this filesystem cannot be mutated.
    fn is_read_only(&self) -> bool;

    /// Checks if a node exists at `path`.
    fn exists(&self, path: &VfsPath) -> bool {
        self.stat(path).is_ok()
    }

    /// Reads the entire file content into a byte vector, bounded by `max_bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::FileTooLarge`] if bytes exceed `max_bytes`, or
    /// standard I/O errors.
    fn read_all(&self, path: &VfsPath, max_bytes: u64) -> Result<Vec<u8>> {
        let meta = self.stat(path)?;
        if meta.is_dir {
            return Err(VfsError::NotAFile(path.clone()));
        }
        if meta.len > max_bytes {
            return Err(VfsError::FileTooLarge {
                path: path.clone(),
                max_bytes,
                actual: meta.len,
            });
        }

        let reader = self.read_stream(path, max_bytes)?;
        let mut buffer = Vec::new();
        let limit = max_bytes.saturating_add(1);
        let mut limited = reader.take(limit);
        limited.read_to_end(&mut buffer)?;

        let bytes_read = buffer.len() as u64;
        if bytes_read > max_bytes {
            return Err(VfsError::FileTooLarge {
                path: path.clone(),
                max_bytes,
                actual: bytes_read,
            });
        }

        Ok(buffer)
    }

    /// Recursively walks the directory tree rooted at `root` using breadth-first traversal.
    ///
    /// Symlinks are never descended into when `options.follow_symlinks` is `false`.
    ///
    /// # Errors
    ///
    /// Propagates directory listing errors or symlink cycle errors when encountered.
    fn walk(&self, root: &VfsPath, options: &WalkOptions) -> Result<Vec<VfsEntry>> {
        let root_meta = self.stat(root)?;
        if !root_meta.is_dir {
            return Ok(vec![VfsEntry::new(root.clone(), root_meta)]);
        }

        let mut results = Vec::new();
        let mut visited_dirs = HashSet::new();
        visited_dirs.insert(root.clone());

        let mut queue = VecDeque::new();
        queue.push_back((root.clone(), 0_usize));

        while let Some((current_dir, current_depth)) = queue.pop_front() {
            if let Some(max) = options.max_depth
                && current_depth >= max
            {
                continue;
            }

            let entries = self.list_dir(&current_dir)?;
            for entry in entries {
                let is_dir = entry.meta.is_dir;
                let is_symlink = entry.meta.is_symlink;
                let child_path = entry.path.clone();
                results.push(entry);

                if is_dir {
                    if !visited_dirs.insert(child_path.clone()) {
                        if options.refuse_cycles {
                            return Err(VfsError::SymlinkCycle(child_path));
                        }
                        continue;
                    }
                    queue.push_back((child_path, current_depth.saturating_add(1)));
                } else if is_symlink
                    && options.follow_symlinks
                    && let Ok(target_meta) = self.stat(&child_path)
                    && target_meta.is_dir
                {
                    if !visited_dirs.insert(child_path.clone()) {
                        if options.refuse_cycles {
                            return Err(VfsError::SymlinkCycle(child_path));
                        }
                        continue;
                    }
                    queue.push_back((child_path, current_depth.saturating_add(1)));
                }
            }
        }

        Ok(results)
    }
}

/// Protocol type for remote network virtual filesystems.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteKind {
    /// SSH File Transfer Protocol (SFTP).
    Sftp,
    /// Web Distributed Authoring and Versioning (WebDAV).
    WebDav,
    /// Standard File Transfer Protocol (FTP).
    Ftp,
    /// File Transfer Protocol over TLS (FTPS).
    Ftps,
}

impl RemoteKind {
    /// Default standard TCP port for this protocol.
    #[must_use]
    pub const fn default_port(&self) -> u16 {
        match self {
            Self::Sftp => 22,
            Self::WebDav => 443,
            Self::Ftp => 21,
            Self::Ftps => 990,
        }
    }

    /// URL scheme identifier for this protocol.
    #[must_use]
    pub const fn scheme(&self) -> &'static str {
        match self {
            Self::Sftp => "sftp",
            Self::WebDav => "webdav",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
        }
    }
}

/// Remote endpoint connection configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEndpoint {
    /// Remote protocol kind.
    pub kind: RemoteKind,
    /// Host name or IP address.
    pub host: String,
    /// TCP port number.
    pub port: u16,
    /// Remote root base path.
    pub base_path: VfsPath,
    /// Username for authentication.
    pub user: Option<String>,
    /// Whether TLS encryption is required.
    pub tls: bool,
}

impl RemoteEndpoint {
    /// Creates a new remote endpoint configuration with the default port.
    #[must_use]
    pub fn new(kind: RemoteKind, host: impl Into<String>, base_path: VfsPath) -> Self {
        let port = kind.default_port();
        let tls = matches!(kind, RemoteKind::WebDav | RemoteKind::Ftps);
        Self {
            kind,
            host: host.into(),
            port,
            base_path,
            user: None,
            tls,
        }
    }

    /// Overrides the default port.
    #[must_use]
    pub const fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Sets the authentication username.
    #[must_use]
    pub fn with_user(mut self, user: impl Into<String>) -> Self {
        self.user = Some(user.into());
        self
    }

    /// Sets the TLS requirement flag.
    #[must_use]
    pub const fn with_tls(mut self, tls: bool) -> Self {
        self.tls = tls;
        self
    }
}

/// Connection state of a remote network filesystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteConnectionState {
    /// Session is connected and authenticated.
    Connected,
    /// Session is disconnected.
    Disconnected,
    /// Connection handshake or reconnection is in progress.
    Connecting,
}

/// Trait extension for remote network filesystems (SFTP, WebDAV, FTP).
pub trait RemoteVfs: Vfs {
    /// Returns the remote protocol kind.
    fn protocol(&self) -> RemoteKind;

    /// Returns the endpoint connection parameters.
    fn endpoint(&self) -> &RemoteEndpoint;

    /// Returns the current connection state.
    fn connection_state(&self) -> RemoteConnectionState;

    /// Disconnects the remote connection.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if disconnect negotiation fails.
    fn disconnect(&mut self) -> Result<()>;

    /// Reconnects the remote connection.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if connection establishment fails.
    fn reconnect(&mut self) -> Result<()>;

    /// Measures round-trip ping latency to the remote host.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::Io`] if disconnected.
    fn ping(&self) -> Result<Duration>;
}

/// Factory closure that opens a [`Vfs`] instance for a scheme-stripped target path/authority.
pub type VfsFactory = Arc<dyn Fn(&str) -> Result<Box<dyn Vfs>> + Send + Sync>;

/// Auto-detects the appropriate built-in VFS scheme from a plain file or directory path.
#[must_use]
pub fn detect_scheme_from_path(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        "zip"
    } else if lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar")
        || lower.ends_with(".gz")
    {
        "tar"
    } else if lower.ends_with(".bcss") {
        "bcss"
    } else {
        "file"
    }
}

/// Parsed components of a VFS URI or plain local path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsUri {
    /// Lowercase scheme identifier (e.g., `"file"`, `"zip"`, `"tar"`, `"bcss"`).
    pub scheme: String,
    /// Scheme-stripped target path or authority (e.g., `"/tmp/archive.zip"`).
    pub target: String,
    /// Optional internal [`VfsPath`] specified after `#` (defaults to root).
    pub subpath: VfsPath,
}

impl VfsUri {
    /// Parses a URI string (`scheme://target[#subpath]`) or auto-detects a plain path.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the optional `#subpath` fragment is invalid.
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        let (main_part, fragment) = match trimmed.split_once('#') {
            Some((left, right)) => (left, Some(right)),
            None => (trimmed, None),
        };

        let subpath = match fragment {
            Some(frag) if !frag.trim().is_empty() => VfsPath::new(frag.trim())?,
            _ => VfsPath::root(),
        };

        if let Some((raw_scheme, raw_target)) = main_part.split_once("://") {
            let scheme = raw_scheme.trim().to_ascii_lowercase();
            if scheme.is_empty() {
                return Err(VfsError::InvalidPath("empty URI scheme".to_string()));
            }
            return Ok(Self {
                scheme,
                target: raw_target.to_string(),
                subpath,
            });
        }

        let detected = detect_scheme_from_path(main_part);
        Ok(Self {
            scheme: detected.to_string(),
            target: main_part.to_string(),
            subpath,
        })
    }
}

fn normalize_ext(raw: &str) -> String {
    raw.trim().trim_start_matches('.').to_ascii_lowercase()
}

/// Metadata describing a registered [`VfsPlugin`] URI/extension provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsProviderDescriptor {
    /// Unique lowercase identifier (e.g. `"local"`, `"zip"`, `"tar_gz"`, `"bcss"`).
    pub id: String,
    /// Human-readable provider title.
    pub title: String,
    /// Handled URI schemes in lowercase without `://` (e.g. `["tar", "tgz"]`).
    pub schemes: Vec<String>,
    /// Optional auto-detected file extensions without leading `.` (e.g. `["zip"]`, `["tar.gz", "tgz"]`).
    pub extensions: Vec<String>,
    /// True if opened VFS instances are always read-only.
    pub read_only: bool,
    /// Priority used when multiple providers match a file extension (higher wins).
    pub priority: i32,
}

impl VfsProviderDescriptor {
    /// Creates a new VFS provider descriptor.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into().trim().to_ascii_lowercase(),
            title: title.into(),
            schemes: Vec::new(),
            extensions: Vec::new(),
            read_only: false,
            priority: 0,
        }
    }

    /// Sets the URI schemes handled by this provider.
    #[must_use]
    pub fn with_schemes<I, S>(mut self, schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.schemes = schemes
            .into_iter()
            .map(|s| s.as_ref().trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    /// Sets the file extensions auto-routed to this provider's primary scheme.
    #[must_use]
    pub fn with_extensions<I, S>(mut self, extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.extensions = extensions
            .into_iter()
            .map(|e| normalize_ext(e.as_ref()))
            .filter(|e| !e.is_empty())
            .collect();
        self
    }

    /// Marks whether this provider opens read-only filesystems.
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Sets extension-matching priority (higher wins).
    #[must_use]
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// Compile-time plugin socket for Virtual Filesystem URI and archive providers.
pub trait VfsPlugin: Send + Sync {
    /// Returns static/configured metadata describing the provider's schemes and extensions.
    fn descriptor(&self) -> VfsProviderDescriptor;

    /// Opens a [`Vfs`] instance for `scheme` (lowercase) and scheme-stripped `target`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError`] if the target cannot be opened or parsed.
    fn open(&self, scheme: &str, target: &str) -> Result<Box<dyn Vfs>>;
}

/// Closure-backed [`VfsPlugin`] adapter used by [`VfsPluginRegistry::register_scheme`].
pub struct FnVfsPlugin {
    descriptor: VfsProviderDescriptor,
    factory: VfsFactory,
}

impl FnVfsPlugin {
    /// Wraps a [`VfsProviderDescriptor`] and [`VfsFactory`] closure as a [`VfsPlugin`].
    #[must_use]
    pub fn new(descriptor: VfsProviderDescriptor, factory: VfsFactory) -> Self {
        Self {
            descriptor,
            factory,
        }
    }
}

impl fmt::Debug for FnVfsPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnVfsPlugin")
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

impl VfsPlugin for FnVfsPlugin {
    fn descriptor(&self) -> VfsProviderDescriptor {
        self.descriptor.clone()
    }

    fn open(&self, _scheme: &str, target: &str) -> Result<Box<dyn Vfs>> {
        (self.factory)(target)
    }
}

/// Thread-safe, cheaply cloneable registry of [`VfsPlugin`] providers injected into host shells.
#[derive(Clone, Default)]
pub struct VfsPluginRegistry {
    plugins: BTreeMap<String, Arc<dyn VfsPlugin>>,
    scheme_map: BTreeMap<String, Arc<dyn VfsPlugin>>,
}

impl fmt::Debug for VfsPluginRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VfsPluginRegistry")
            .field("schemes", &self.schemes())
            .field("providers", &self.plugins.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl VfsPluginRegistry {
    /// Creates an empty [`VfsPluginRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Alias for [`Self::new`].
    #[must_use]
    pub fn empty() -> Self {
        Self::new()
    }

    /// Registers a boxed [`VfsPlugin`], binding its `id` and all declared `schemes`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the plugin `id` or `schemes` list is empty.
    pub fn register(&mut self, plugin: Box<dyn VfsPlugin>) -> Result<()> {
        self.register_arc(Arc::from(plugin))
    }

    /// Registers an `Arc`-wrapped [`VfsPlugin`].
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the plugin `id` or `schemes` list is empty.
    pub fn register_arc(&mut self, plugin: Arc<dyn VfsPlugin>) -> Result<()> {
        let desc = plugin.descriptor();
        let id = desc.id.trim().to_ascii_lowercase();
        if id.is_empty() {
            return Err(VfsError::InvalidPath(
                "VfsPlugin descriptor id must not be empty".to_string(),
            ));
        }
        if desc.schemes.is_empty() {
            return Err(VfsError::InvalidPath(format!(
                "VfsPlugin '{id}' must declare at least one URI scheme"
            )));
        }
        for raw_scheme in &desc.schemes {
            let scheme = raw_scheme.trim().to_ascii_lowercase();
            if !scheme.is_empty() {
                self.scheme_map.insert(scheme, Arc::clone(&plugin));
            }
        }
        self.plugins.insert(id, plugin);
        Ok(())
    }

    /// Registers or replaces an ad-hoc closure factory for a single `scheme`.
    pub fn register_scheme(&mut self, scheme: impl Into<String>, factory: VfsFactory) {
        let key = scheme.into().trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let desc = VfsProviderDescriptor::new(format!("scheme:{key}"), format!("{key}://"))
            .with_schemes([key.as_str()]);
        let _ = self.register(Box::new(FnVfsPlugin::new(desc, factory)));
    }

    /// Returns the number of registered provider plugins.
    #[must_use]
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Returns `true` if no providers are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Looks up a registered [`VfsPlugin`] by provider `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Arc<dyn VfsPlugin>> {
        self.plugins.get(&id.trim().to_ascii_lowercase())
    }

    /// Returns `true` if a provider is registered for `scheme`.
    #[must_use]
    pub fn supports(&self, scheme: &str) -> bool {
        self.scheme_map
            .contains_key(&scheme.trim().to_ascii_lowercase())
    }

    /// Returns all registered scheme names in deterministic sorted order.
    #[must_use]
    pub fn schemes(&self) -> Vec<String> {
        self.scheme_map.keys().cloned().collect()
    }

    /// Returns all registered [`VfsProviderDescriptor`] records in deterministic `id` order.
    #[must_use]
    pub fn descriptors(&self) -> Vec<VfsProviderDescriptor> {
        self.plugins.values().map(|p| p.descriptor()).collect()
    }

    /// Infers the primary URI scheme for a plain path using registered plugin extensions,
    /// falling back to [`detect_scheme_from_path`].
    #[must_use]
    pub fn infer_scheme_for_path(&self, path: &str) -> String {
        let lower = path.trim().to_ascii_lowercase();
        let mut best: Option<(usize, i32, String)> = None;
        for plugin in self.plugins.values() {
            let desc = plugin.descriptor();
            let Some(primary_scheme) = desc.schemes.first() else {
                continue;
            };
            for ext in &desc.extensions {
                let norm = normalize_ext(ext);
                if norm.is_empty() {
                    continue;
                }
                let dotted = format!(".{norm}");
                if lower.ends_with(&dotted) {
                    let rank = (dotted.len(), desc.priority);
                    let replace = match &best {
                        None => true,
                        Some((best_len, best_prio, _)) => rank > (*best_len, *best_prio),
                    };
                    if replace {
                        best = Some((dotted.len(), desc.priority, primary_scheme.clone()));
                    }
                }
            }
        }
        if let Some((_, _, scheme)) = best {
            scheme
        } else {
            detect_scheme_from_path(path).to_string()
        }
    }

    /// Parses a URI or plain path using registered plugin extensions for auto-detection.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::InvalidPath`] if the URI scheme or `#subpath` fragment is malformed.
    pub fn parse_uri(&self, input: &str) -> Result<VfsUri> {
        let trimmed = input.trim();
        let (main_part, fragment) = match trimmed.split_once('#') {
            Some((left, right)) => (left, Some(right)),
            None => (trimmed, None),
        };
        let subpath = match fragment {
            Some(frag) if !frag.trim().is_empty() => VfsPath::new(frag.trim())?,
            _ => VfsPath::root(),
        };
        if let Some((raw_scheme, raw_target)) = main_part.split_once("://") {
            let scheme = raw_scheme.trim().to_ascii_lowercase();
            if scheme.is_empty() {
                return Err(VfsError::InvalidPath("empty URI scheme".to_string()));
            }
            return Ok(VfsUri {
                scheme,
                target: raw_target.to_string(),
                subpath,
            });
        }
        Ok(VfsUri {
            scheme: self.infer_scheme_for_path(main_part),
            target: main_part.to_string(),
            subpath,
        })
    }

    /// Returns `true` when `uri_or_path` uses an explicit `scheme://`, a `#subpath`
    /// fragment, or a non-`file` scheme inferred from registered plugin extensions.
    #[must_use]
    pub fn is_virtual_or_scoped_uri(&self, uri_or_path: &str) -> bool {
        let trimmed = uri_or_path.trim();
        trimmed.contains("://")
            || trimmed.contains('#')
            || self.infer_scheme_for_path(trimmed) != "file"
    }

    /// Opens a [`Vfs`] from a URI or plain path, discarding any `#subpath` fragment.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// or propagates the underlying [`VfsPlugin::open`] error.
    pub fn open(&self, uri_or_path: &str) -> Result<Box<dyn Vfs>> {
        let (vfs, _subpath) = self.open_with_subpath(uri_or_path)?;
        Ok(vfs)
    }

    /// Opens a [`Vfs`] from a URI or plain path and scopes its root to `#subpath` when present.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// [`VfsError::InvalidPath`] if malformed, or propagates the underlying open error.
    pub fn open_scoped(&self, uri_or_path: &str) -> Result<Box<dyn Vfs>> {
        let (vfs, subpath) = self.open_with_subpath(uri_or_path)?;
        Ok(SubpathVfs::wrap(vfs, subpath))
    }

    /// Opens a [`Vfs`] from a URI or plain path and returns its parsed `#subpath`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// [`VfsError::InvalidPath`] if malformed, or propagates the underlying open error.
    pub fn open_with_subpath(&self, uri_or_path: &str) -> Result<(Box<dyn Vfs>, VfsPath)> {
        let parsed = self.parse_uri(uri_or_path)?;
        let plugin = self.scheme_map.get(&parsed.scheme).ok_or_else(|| {
            VfsError::UnsupportedFormat(format!(
                "no VFS provider registered for scheme '{}://'",
                parsed.scheme
            ))
        })?;
        let vfs = plugin.open(&parsed.scheme, &parsed.target)?;
        Ok((vfs, parsed.subpath))
    }
}

/// [`Vfs`] view adapter that scopes an opened filesystem to a relative `#subpath` directory.
pub struct SubpathVfs {
    inner: Box<dyn Vfs>,
    prefix: VfsPath,
}

impl SubpathVfs {
    /// Wraps `inner` rooted at `prefix` (no-op if `prefix` is already root).
    #[must_use]
    pub fn wrap(inner: Box<dyn Vfs>, prefix: VfsPath) -> Box<dyn Vfs> {
        if prefix.is_root() {
            inner
        } else {
            Box::new(Self { inner, prefix })
        }
    }

    fn map_path(&self, rel: &VfsPath) -> Result<VfsPath> {
        if rel.is_root() {
            Ok(self.prefix.clone())
        } else {
            self.prefix.join(rel.as_str())
        }
    }
}

impl Vfs for SubpathVfs {
    fn list_dir(&self, path: &VfsPath) -> Result<Vec<VfsEntry>> {
        let full = self.map_path(path)?;
        let listed = self.inner.list_dir(&full)?;
        let mut out = Vec::with_capacity(listed.len());
        for entry in listed {
            let rel_path = entry
                .path
                .strip_prefix(&self.prefix)
                .or_else(|| VfsPath::new(&entry.name).ok())
                .unwrap_or_else(VfsPath::root);
            out.push(VfsEntry {
                path: rel_path,
                name: entry.name,
                meta: entry.meta,
            });
        }
        Ok(out)
    }

    fn stat(&self, path: &VfsPath) -> Result<VfsMeta> {
        let full = self.map_path(path)?;
        self.inner.stat(&full)
    }

    fn read_stream(&self, path: &VfsPath, max_bytes: u64) -> Result<Box<dyn Read + Send>> {
        let full = self.map_path(path)?;
        self.inner.read_stream(&full, max_bytes)
    }

    fn write_atomic(&self, path: &VfsPath, bytes: &[u8]) -> Result<()> {
        let full = self.map_path(path)?;
        self.inner.write_atomic(&full, bytes)
    }

    fn delete(&self, path: &VfsPath) -> Result<()> {
        let full = self.map_path(path)?;
        self.inner.delete(&full)
    }

    fn is_read_only(&self) -> bool {
        self.inner.is_read_only()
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
    use std::io::Cursor;

    struct DummyPlugin;

    struct DummyFs {
        label: String,
    }

    impl Vfs for DummyFs {
        fn list_dir(&self, _path: &VfsPath) -> Result<Vec<VfsEntry>> {
            Ok(vec![VfsEntry::new(
                VfsPath::new("marker.txt")?,
                VfsMeta::file(self.label.len() as u64, None, None),
            )])
        }

        fn stat(&self, path: &VfsPath) -> Result<VfsMeta> {
            if path.is_root() {
                Ok(VfsMeta::directory(None))
            } else if path.as_str() == "marker.txt" {
                Ok(VfsMeta::file(self.label.len() as u64, None, None))
            } else {
                Err(VfsError::NotFound(path.clone()))
            }
        }

        fn read_stream(&self, path: &VfsPath, _max_bytes: u64) -> Result<Box<dyn Read + Send>> {
            if path.as_str() == "marker.txt" {
                Ok(Box::new(Cursor::new(self.label.clone().into_bytes())))
            } else {
                Err(VfsError::NotFound(path.clone()))
            }
        }

        fn write_atomic(&self, _path: &VfsPath, _bytes: &[u8]) -> Result<()> {
            Err(VfsError::ReadOnly)
        }

        fn delete(&self, _path: &VfsPath) -> Result<()> {
            Err(VfsError::ReadOnly)
        }

        fn is_read_only(&self) -> bool {
            true
        }
    }

    impl VfsPlugin for DummyPlugin {
        fn descriptor(&self) -> VfsProviderDescriptor {
            VfsProviderDescriptor::new("7z", "7-Zip Archive")
                .with_schemes(["7z"])
                .with_extensions([".7z"])
                .with_read_only(true)
                .with_priority(20)
        }

        fn open(&self, scheme: &str, target: &str) -> Result<Box<dyn Vfs>> {
            Ok(Box::new(DummyFs {
                label: format!("{scheme}:{target}"),
            }))
        }
    }

    #[test]
    fn vfs_path_rejects_traversal_and_normalizes_slashes() {
        assert!(VfsPath::new("../secret").is_err());
        assert!(VfsPath::new("a/../../b").is_err());
        let clean = VfsPath::new("\\src//lib.rs").expect("valid path");
        assert_eq!(clean.as_str(), "src/lib.rs");
        assert_eq!(clean.extension(), Some("rs"));
    }

    #[test]
    fn vfs_path_rejects_colon_components() {
        for raw in [
            "C:foo",
            "C:\\Windows\\System32",
            "C:/temp/evil.txt",
            "sub/D:relative.txt",
            "notes.txt:Zone.Identifier",
        ] {
            let err = VfsPath::new(raw).expect_err("colon component must be rejected");
            assert!(
                matches!(err, VfsError::InvalidPath(_)),
                "unexpected error for {raw:?}: {err}"
            );
        }

        let valid = VfsPath::new("sub/file.txt").expect("valid path");
        assert!(matches!(
            valid.with_file_name("C:evil.txt"),
            Err(VfsError::InvalidPath(_))
        ));
    }

    #[test]
    fn plugin_registry_routes_custom_schemes_and_extensions() {
        let mut reg = VfsPluginRegistry::new();
        reg.register(Box::new(DummyPlugin))
            .expect("register dummy 7z plugin");
        assert!(reg.supports("7z"));
        assert_eq!(reg.infer_scheme_for_path("/tmp/release.7z"), "7z");

        let (vfs, sub) = reg
            .open_with_subpath("/tmp/release.7z#marker.txt")
            .expect("auto-open .7z");
        assert_eq!(sub.as_str(), "marker.txt");
        let bytes = vfs.read_all(&sub, 1024).expect("read marker");
        assert_eq!(bytes, b"7z:/tmp/release.7z");
    }

    #[test]
    fn rejects_empty_plugin_id_or_missing_schemes() {
        let mut reg = VfsPluginRegistry::new();
        let bad_id = FnVfsPlugin::new(
            VfsProviderDescriptor::new("", "Bad").with_schemes(["x"]),
            Arc::new(|_| Err(VfsError::ReadOnly)),
        );
        assert!(reg.register(Box::new(bad_id)).is_err());

        let no_schemes = FnVfsPlugin::new(
            VfsProviderDescriptor::new("empty", "No Schemes"),
            Arc::new(|_| Err(VfsError::ReadOnly)),
        );
        assert!(reg.register(Box::new(no_schemes)).is_err());
    }
}
