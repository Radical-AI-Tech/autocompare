//! IPC command registry root (Wave 1R).
//!
//! # Ownership
//!
//! Wave 1R owns this file. The domain modules are owned by their
//! respective leaves — this file only re-exports them and must not add
//! logic. `lib.rs` registers every `#[tauri::command]` below in
//! `tauri::generate_handler![...]` and mirrors the names in `COMMANDS`
//! (audit trail); keep the three lists in sync.

#![forbid(unsafe_code)]

pub mod comparator;
pub mod folder;
pub mod grammar;
pub mod hex;
pub mod media;
pub mod merge;
pub mod script;
pub mod session;
pub mod sync;
pub mod table;
pub mod text;
mod text_save;
pub mod updater;
pub mod vfs_format;

pub use text::{FileMetaDto, read_file_meta, read_file_meta_with_vfs};
