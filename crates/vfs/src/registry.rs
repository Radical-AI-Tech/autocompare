//! URI-routed Virtual Filesystem registry and built-in [`VfsPlugin`] providers.
//!
//! Wraps [`autocompare_vfs_api::VfsPluginRegistry`] with built-in providers for
//! `file://` ([`LocalFsPlugin`]), `zip://` ([`ZipFsPlugin`]), `tar://` / `tgz://`
//! ([`TarGzFsPlugin`]), and `bcss://` ([`SnapshotFsPlugin`]) while allowing L3
//! hosts (`src-tauri`, `autocompare-server`, `autocompare-cli`) to inject
//! [`VfsPluginRegistry`] directly.

#![forbid(unsafe_code)]

use std::path::Path;

pub use autocompare_vfs_api::{
    FnVfsPlugin, SubpathVfs, VfsFactory, VfsPlugin, VfsPluginRegistry, VfsProviderDescriptor,
    VfsUri, detect_scheme_from_path,
};

use crate::archive_tar::TarGzFs;
use crate::archive_zip::ZipFs;
use crate::error::VfsError;
use crate::local::LocalFs;
use crate::path::VfsPath;
use crate::snapshot::SnapshotFs;
use crate::trait_def::Vfs;

/// Built-in local directory [`VfsPlugin`] (`file://`).
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalFsPlugin;

impl VfsPlugin for LocalFsPlugin {
    fn descriptor(&self) -> VfsProviderDescriptor {
        VfsProviderDescriptor::new("local", "Local Filesystem")
            .with_schemes(["file"])
            .with_read_only(false)
            .with_priority(-100)
    }

    fn open(&self, _scheme: &str, target: &str) -> Result<Box<dyn Vfs>, VfsError> {
        let fs = LocalFs::new(Path::new(target))?;
        Ok(Box::new(fs))
    }
}

/// Built-in `.zip` archive [`VfsPlugin`] (`zip://`).
#[derive(Debug, Default, Clone, Copy)]
pub struct ZipFsPlugin;

impl VfsPlugin for ZipFsPlugin {
    fn descriptor(&self) -> VfsProviderDescriptor {
        VfsProviderDescriptor::new("zip", "Zip Archive")
            .with_schemes(["zip"])
            .with_extensions(["zip"])
            .with_read_only(true)
            .with_priority(20)
    }

    fn open(&self, _scheme: &str, target: &str) -> Result<Box<dyn Vfs>, VfsError> {
        let fs = ZipFs::open_file(Path::new(target))?;
        Ok(Box::new(fs))
    }
}

/// Built-in `.tar` / `.tar.gz` / `.tgz` archive [`VfsPlugin`] (`tar://`, `tgz://`).
#[derive(Debug, Default, Clone, Copy)]
pub struct TarGzFsPlugin;

impl VfsPlugin for TarGzFsPlugin {
    fn descriptor(&self) -> VfsProviderDescriptor {
        VfsProviderDescriptor::new("tar_gz", "Tar / Gzip Archive")
            .with_schemes(["tar", "tgz"])
            .with_extensions(["tar.gz", "tgz", "tar", "gz"])
            .with_read_only(true)
            .with_priority(20)
    }

    fn open(&self, _scheme: &str, target: &str) -> Result<Box<dyn Vfs>, VfsError> {
        let fs = TarGzFs::open_file(Path::new(target))?;
        Ok(Box::new(fs))
    }
}

/// Built-in `.bcss` session snapshot [`VfsPlugin`] (`bcss://`).
#[derive(Debug, Default, Clone, Copy)]
pub struct SnapshotFsPlugin;

impl VfsPlugin for SnapshotFsPlugin {
    fn descriptor(&self) -> VfsProviderDescriptor {
        VfsProviderDescriptor::new("bcss", "Session Snapshot (.bcss)")
            .with_schemes(["bcss"])
            .with_extensions(["bcss"])
            .with_read_only(true)
            .with_priority(25)
    }

    fn open(&self, _scheme: &str, target: &str) -> Result<Box<dyn Vfs>, VfsError> {
        let fs = SnapshotFs::open_file(Path::new(target))?;
        Ok(Box::new(fs))
    }
}

/// Returns boxed instances of all 4 built-in [`VfsPlugin`] providers.
#[must_use]
pub fn builtin_vfs_plugins() -> Vec<Box<dyn VfsPlugin>> {
    vec![
        Box::new(LocalFsPlugin),
        Box::new(ZipFsPlugin),
        Box::new(TarGzFsPlugin),
        Box::new(SnapshotFsPlugin),
    ]
}

/// Constructs a [`VfsPluginRegistry`] pre-populated with all built-in [`VfsPlugin`] providers.
#[must_use]
pub fn default_vfs_plugin_registry() -> VfsPluginRegistry {
    let mut reg = VfsPluginRegistry::new();
    for plugin in builtin_vfs_plugins() {
        let _ = reg.register(plugin);
    }
    reg
}

/// Extensible registry mapping URI schemes and extensions to [`VfsPlugin`] providers.
#[derive(Clone, Default)]
pub struct VfsRegistry {
    inner: VfsPluginRegistry,
}

impl std::fmt::Debug for VfsRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VfsRegistry")
            .field("schemes", &self.schemes())
            .finish()
    }
}

impl VfsRegistry {
    /// Creates an empty registry with no schemes registered.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            inner: VfsPluginRegistry::empty(),
        }
    }

    /// Creates a registry pre-populated with all built-in VFS providers:
    /// `file://`, `zip://`, `tar://`, `tgz://`, and `bcss://`.
    #[must_use]
    pub fn with_builtins() -> Self {
        Self {
            inner: default_vfs_plugin_registry(),
        }
    }

    /// Wraps an existing [`VfsPluginRegistry`].
    #[must_use]
    pub const fn from_plugin_registry(inner: VfsPluginRegistry) -> Self {
        Self { inner }
    }

    /// Borrows the underlying [`VfsPluginRegistry`].
    #[must_use]
    pub const fn as_plugin_registry(&self) -> &VfsPluginRegistry {
        &self.inner
    }

    /// Consumes this wrapper and returns the inner [`VfsPluginRegistry`].
    #[must_use]
    pub fn into_plugin_registry(self) -> VfsPluginRegistry {
        self.inner
    }

    /// Registers a [`VfsPlugin`] implementation directly.
    ///
    /// # Errors
    ///
    /// Propagates [`VfsError::InvalidPath`] if the plugin descriptor is invalid.
    pub fn register_plugin(&mut self, plugin: Box<dyn VfsPlugin>) -> Result<(), VfsError> {
        self.inner.register(plugin)
    }

    /// Registers or replaces the factory closure for `scheme` (normalized to ASCII lowercase).
    pub fn register_scheme(&mut self, scheme: impl Into<String>, factory: VfsFactory) {
        self.inner.register_scheme(scheme, factory);
    }

    /// Returns metadata for all registered [`VfsPlugin`] providers.
    #[must_use]
    pub fn descriptors(&self) -> Vec<VfsProviderDescriptor> {
        self.inner.descriptors()
    }

    /// Returns `true` if a provider is registered for `scheme`.
    #[must_use]
    pub fn supports(&self, scheme: &str) -> bool {
        self.inner.supports(scheme)
    }

    /// Returns all registered scheme names in deterministic sorted order.
    #[must_use]
    pub fn schemes(&self) -> Vec<String> {
        self.inner.schemes()
    }

    /// Opens a [`Vfs`] from a URI or plain path, discarding any `#subpath` fragment.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// or propagates any underlying VFS open error.
    pub fn open(&self, uri_or_path: &str) -> Result<Box<dyn Vfs>, VfsError> {
        self.inner.open(uri_or_path)
    }

    /// Opens a [`Vfs`] from a URI or plain path and scopes its root to `#subpath` when present.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// or propagates any underlying VFS open error.
    pub fn open_scoped(&self, uri_or_path: &str) -> Result<Box<dyn Vfs>, VfsError> {
        self.inner.open_scoped(uri_or_path)
    }

    /// Opens a [`Vfs`] from a URI or plain path and also returns its parsed `#subpath`.
    ///
    /// # Errors
    ///
    /// Returns [`VfsError::UnsupportedFormat`] if the scheme is not registered,
    /// [`VfsError::InvalidPath`] if the URI or fragment is malformed, or propagates
    /// the underlying VFS open error.
    pub fn open_with_subpath(
        &self,
        uri_or_path: &str,
    ) -> Result<(Box<dyn Vfs>, VfsPath), VfsError> {
        self.inner.open_with_subpath(uri_or_path)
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
    use std::sync::Arc;

    use crate::archive_tar::create_tar_gz_archive;
    use crate::archive_zip::create_zip_archive;
    use crate::snapshot::{SnapshotDocument, SnapshotEntry, serialize_bcss_json};

    #[test]
    fn parses_uris_and_autodetects_plain_paths() {
        let u1 = VfsUri::parse("zip:///tmp/release.zip#src/lib.rs").expect("parse zip uri");
        assert_eq!(u1.scheme, "zip");
        assert_eq!(u1.target, "/tmp/release.zip");
        assert_eq!(u1.subpath.as_str(), "src/lib.rs");

        let u2 = VfsUri::parse("/tmp/backup.tar.gz").expect("parse tar.gz path");
        assert_eq!(u2.scheme, "tar");
        assert_eq!(u2.target, "/tmp/backup.tar.gz");
        assert!(u2.subpath.is_root());

        let u3 = VfsUri::parse("/tmp/snap.bcss").expect("parse bcss path");
        assert_eq!(u3.scheme, "bcss");

        let u4 = VfsUri::parse("/tmp/project").expect("parse local dir");
        assert_eq!(u4.scheme, "file");
    }

    fn make_temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "autocompare_vfs_reg_{}_{}",
            label,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir temp");
        dir
    }

    #[test]
    fn opens_local_zip_tar_and_bcss_through_registry() {
        let reg = VfsRegistry::with_builtins();
        assert_eq!(reg.descriptors().len(), 4);
        assert!(reg.supports("file"));
        assert!(reg.supports("zip"));
        assert!(reg.supports("tar"));
        assert!(reg.supports("tgz"));
        assert!(reg.supports("bcss"));

        let tmp = make_temp_dir("builtins");
        std::fs::write(tmp.join("hello.txt"), b"world").expect("write hello");

        let file_uri = format!("file://{}#hello.txt", tmp.display());
        let (local_vfs, sub) = reg.open_with_subpath(&file_uri).expect("open file://");
        assert_eq!(sub.as_str(), "hello.txt");
        assert_eq!(local_vfs.read_all(&sub, 1024).expect("read"), b"world");

        let zip_path = tmp.join("bundle.zip");
        let entry_path = VfsPath::new("nested/a.txt").expect("vfs path");
        let zip_bytes = create_zip_archive(&[(&entry_path, b"from-zip")]).expect("zip");
        std::fs::write(&zip_path, zip_bytes).expect("write zip");

        let zip_uri = format!("zip://{}#nested/a.txt", zip_path.display());
        let (zip_vfs, zsub) = reg.open_with_subpath(&zip_uri).expect("open zip://");
        assert_eq!(
            zip_vfs.read_all(&zsub, 1024).expect("read zip"),
            b"from-zip"
        );

        let tar_path = tmp.join("bundle.tar.gz");
        let tar_bytes = create_tar_gz_archive(&[(&entry_path, b"from-tar")]).expect("tar");
        std::fs::write(&tar_path, tar_bytes).expect("write tar");

        let tar_vfs = reg
            .open(&tar_path.display().to_string())
            .expect("open tar.gz");
        assert_eq!(
            tar_vfs.read_all(&entry_path, 1024).expect("read tar"),
            b"from-tar"
        );

        let bcss_path = tmp.join("tree.bcss");
        let mut doc = SnapshotDocument::new("demo");
        doc.add_entry(SnapshotEntry {
            path: "README.md".to_string(),
            is_dir: false,
            size: 42,
            modified_epoch_secs: Some(1_700_000_000),
            crc32: Some(1234),
            readonly: false,
        });
        std::fs::write(&bcss_path, serialize_bcss_json(&doc).expect("bcss json"))
            .expect("write bcss");

        let bcss_uri = format!("bcss://{}", bcss_path.display());
        let bcss_vfs = reg.open(&bcss_uri).expect("open bcss://");
        let readme = VfsPath::new("README.md").expect("readme path");
        assert_eq!(bcss_vfs.stat(&readme).expect("stat").len, 42);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_unknown_scheme_and_allows_custom_registration() {
        let mut reg = VfsRegistry::with_builtins();
        let err = match reg.open("s3://my-bucket/prefix") {
            Err(e) => e,
            Ok(_) => panic!("expected UnsupportedFormat for s3://"),
        };
        assert!(matches!(err, VfsError::UnsupportedFormat(_)));

        let root = make_temp_dir("custom");
        let root_clone = root.clone();
        reg.register_scheme(
            "mem-alias",
            Arc::new(move |_target: &str| Ok(Box::new(LocalFs::new(&root_clone)?))),
        );
        assert!(reg.supports("mem-alias"));
        let vfs = reg.open("mem-alias://anything").expect("open custom");
        assert!(!vfs.is_read_only());
        let _ = std::fs::remove_dir_all(&root);
    }
}
