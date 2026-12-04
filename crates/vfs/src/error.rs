//! Error types and third-party error mappers for VFS operations.

#![forbid(unsafe_code)]

pub use autocompare_vfs_api::{Result, VfsError};

use autocompare_vfs_api::VfsPath;

pub(crate) fn map_json_error(err: serde_json::Error) -> VfsError {
    VfsError::CorruptedArchive(err.to_string())
}

pub(crate) fn map_zip_error(err: zip::result::ZipError) -> VfsError {
    match err {
        zip::result::ZipError::Io(io_err) => VfsError::Io(io_err),
        zip::result::ZipError::FileNotFound => VfsError::NotFound(VfsPath::root()),
        zip::result::ZipError::InvalidArchive(msg) => VfsError::CorruptedArchive(msg.to_string()),
        zip::result::ZipError::UnsupportedArchive(msg) => {
            VfsError::UnsupportedFormat(msg.to_string())
        }
        other => VfsError::CorruptedArchive(other.to_string()),
    }
}
