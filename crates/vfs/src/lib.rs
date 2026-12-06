//! Virtual filesystem abstraction layer for AutoCompare.
//!
//! Provides symlink-safe [`Vfs`] and [`VfsPlugin`] implementations over:
//! - Local physical filesystems ([`LocalFs`], [`LocalFsPlugin`])
//! - Pure-Rust Zip archives ([`ZipFs`], [`ZipFsPlugin`])
//! - Pure-Rust Tar and Tar.gz archives ([`TarGzFs`], [`TarGzFsPlugin`])
//! - Beyond Compare Session Snapshot (`.bcss`) persistence ([`SnapshotFs`], [`SnapshotFsPlugin`])
//!
//! Layer 1: Domain & VFS implementations built over Layer 0 [`autocompare_vfs_api`].

#![forbid(unsafe_code)]

/// Maximum uncompressed size of a single archive entry or `.bcss` snapshot payload (64 MiB).
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum total size of an archive file or cumulative decompressed archive payload (1 GiB).
pub const MAX_ARCHIVE_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Maximum serialized or decompressed size of a `.bcss` session snapshot (64 MiB).
pub const MAX_SNAPSHOT_BYTES: u64 = MAX_ARCHIVE_ENTRY_BYTES;

pub mod archive_tar;
pub mod archive_zip;
pub mod error;
pub mod local;
pub mod path;
pub mod registry;
pub mod snapshot;
pub mod trait_def;

pub use archive_tar::{
    TarGzFs, create_tar_archive, create_tar_from_vfs, create_tar_gz_archive, create_tar_gz_from_vfs,
};
pub use archive_zip::{ArchiveFs, ZipFs, create_zip_archive, create_zip_from_vfs};
pub use error::VfsError;
pub use local::LocalFs;
pub use path::{VfsPath, VfsPathAncestors};
pub use registry::{
    FnVfsPlugin, LocalFsPlugin, SnapshotFsPlugin, SubpathVfs, TarGzFsPlugin, VfsFactory, VfsPlugin,
    VfsPluginRegistry, VfsProviderDescriptor, VfsRegistry, VfsUri, ZipFsPlugin,
    builtin_vfs_plugins, default_vfs_plugin_registry, detect_scheme_from_path,
};
pub use snapshot::{
    BCSS_SCHEMA_VERSION, DetailedSnapshotDiff, SnapshotDiffSummary, SnapshotDocument,
    SnapshotEntry, SnapshotFs, create_deep_snapshot, create_shallow_snapshot, create_snapshot,
    create_snapshot_with_options, deserialize_bcss, serialize_bcss_compressed, serialize_bcss_json,
};
pub use trait_def::{Vfs, VfsEntry, VfsMeta, WalkOptions};
