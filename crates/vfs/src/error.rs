//! Error types and third-party error mappers for VFS operations.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub use autocompare_vfs_api::{Result, VfsError};

use autocompare_vfs_api::VfsPath;

pub(crate) fn read_capped_with<R, F>(
    reader: R,
    path: &VfsPath,
    max_bytes: u64,
    map_io: F,
) -> std::result::Result<Vec<u8>, VfsError>
where
    R: Read,
    F: FnOnce(io::Error) -> VfsError,
{
    let mut buffer = Vec::new();
    let limit = max_bytes.saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut buffer)
        .map_err(map_io)?;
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

pub(crate) fn read_local_file_capped(
    path: &Path,
    max_bytes: u64,
) -> std::result::Result<Vec<u8>, VfsError> {
    let file = File::open(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => VfsError::NotFound(VfsPath::root()),
        io::ErrorKind::PermissionDenied => VfsError::PermissionDenied(VfsPath::root()),
        _ => VfsError::Io(err),
    })?;
    if let Ok(meta) = file.metadata()
        && meta.is_file()
        && meta.len() > max_bytes
    {
        return Err(VfsError::FileTooLarge {
            path: VfsPath::root(),
            max_bytes,
            actual: meta.len(),
        });
    }
    read_capped_with(file, &VfsPath::root(), max_bytes, VfsError::Io)
}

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
