#![forbid(unsafe_code)]
// Release builds on Windows must not open a console window next to the GUI.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Tauri v2 desktop shell entry point.
//!
//! Selects the concrete [`StorageBackend`] plugin once at process startup,
//! runs one-time legacy `sessions/*.json` migration into the store, and hands
//! `Box<dyn StorageBackend>` to [`autocompare_desktop_lib::run_with_store`],
//! keeping all downstream IPC commands backend-agnostic.

fn main() {
    let store = autocompare_desktop_lib::open_default_store();
    autocompare_desktop_lib::run_with_store(store);
}
