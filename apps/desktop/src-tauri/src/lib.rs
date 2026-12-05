#![forbid(unsafe_code)]

//! Tauri v2 desktop shell library.
//!
//! Full IPC surface registered below (`commands/*`). Concrete storage engines,
//! comparator registries, grammar registries, VFS provider registries, and
//! format converter registries are injected once at startup via [`run_with_store`],
//! [`run_with_plugins`], [`run_with_all_plugins`], or [`run_with_registries`];
//! no command module depends on a specific storage implementation crate.

pub mod commands;
pub mod menu;
pub mod state;

use std::path::{Path, PathBuf};

use autocompare_comparator_api::ComparatorRegistry;
use autocompare_compare::{
    FORMATS_TOML_FILENAME, default_comparator_registry, default_format_plugin_registry,
    load_format_plugin_registry_from_paths_with_base,
};
use autocompare_diff::default_grammar_registry;
use autocompare_format_api::FormatPluginRegistry;
use autocompare_grammar_api::GrammarRegistry;
use autocompare_store_api::{MemoryStore, StorageBackend};
use autocompare_vfs_api::VfsPluginRegistry;
use state::AppState;

/// Legacy pre-`redb` temporary directory (`<tmp>/autocompare-desktop`) scanned once
/// during startup migration so existing saved sessions carry over seamlessly.
#[must_use]
pub fn legacy_tmp_data_dir() -> PathBuf {
    std::env::temp_dir().join("autocompare-desktop")
}

/// Durable OS local application-data directory (`dirs::data_local_dir()/autocompare`),
/// overridable via `AUTOCOMPARE_DATA_DIR` for isolated CI / test runs.
///
/// Never places dotfiles directly under `$HOME`.
#[must_use]
pub fn default_desktop_data_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_DATA_DIR")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    dirs::data_local_dir()
        .map(|d| d.join("autocompare"))
        .unwrap_or_else(legacy_tmp_data_dir)
}

/// Default persistent database path (`<app_data_dir>/store.redb`).
#[must_use]
pub fn default_desktop_store_path() -> PathBuf {
    default_desktop_data_dir().join("store.redb")
}

/// Returns the writable app config `autocompare.formats.toml` path targeted by `format_save_config`:
/// `AUTOCOMPARE_FORMATS_CONFIG` if set, `<AUTOCOMPARE_DATA_DIR>/autocompare.formats.toml` when
/// `AUTOCOMPARE_DATA_DIR` is active, else `<config_dir>/autocompare/autocompare.formats.toml`
/// (falling back to `<data_dir>/autocompare.formats.toml`).
#[must_use]
pub fn default_desktop_format_config_path(data_dir: &Path) -> PathBuf {
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_FORMATS_CONFIG")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    if std::env::var_os("AUTOCOMPARE_DATA_DIR").is_some_and(|v| !v.is_empty()) {
        return data_dir.join(FORMATS_TOML_FILENAME);
    }
    dirs::config_dir()
        .map(|cfg| cfg.join("autocompare").join(FORMATS_TOML_FILENAME))
        .unwrap_or_else(|| data_dir.join(FORMATS_TOML_FILENAME))
}

/// Collects candidate `autocompare.formats.toml` paths in ascending precedence order:
/// `<data_dir>/autocompare.formats.toml`, `<config_dir>/autocompare/autocompare.formats.toml`,
/// `<cwd>/autocompare.formats.toml`, and optional `AUTOCOMPARE_FORMATS_CONFIG`.
#[must_use]
pub fn discover_desktop_format_config_paths(data_dir: &Path) -> Vec<PathBuf> {
    let mut paths = vec![data_dir.join(FORMATS_TOML_FILENAME)];
    if let Some(cfg_root) = dirs::config_dir() {
        paths.push(cfg_root.join("autocompare").join(FORMATS_TOML_FILENAME));
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join(FORMATS_TOML_FILENAME));
    }
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_FORMATS_CONFIG")
        && !custom.is_empty()
    {
        paths.push(PathBuf::from(custom));
    }
    paths
}

/// Collects candidate `autocompare.formats.toml` paths in ascending precedence order,
/// ensuring `target_config_path` is included in the overlay stack.
#[must_use]
pub fn desktop_format_candidate_paths(data_dir: &Path, target_config_path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![data_dir.join(FORMATS_TOML_FILENAME)];
    if let Some(cfg_root) = dirs::config_dir() {
        paths.push(cfg_root.join("autocompare").join(FORMATS_TOML_FILENAME));
    }
    paths.push(target_config_path.to_path_buf());
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join(FORMATS_TOML_FILENAME));
    }
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_FORMATS_CONFIG")
        && !custom.is_empty()
    {
        paths.push(PathBuf::from(custom));
    }
    paths
}

/// Reads the highest-precedence valid `autocompare.formats.toml` from desktop candidate paths.
#[must_use]
pub fn load_desktop_effective_formats_toml(
    data_dir: &Path,
    target_config_path: &Path,
) -> (Option<(PathBuf, String)>, Vec<String>) {
    let paths = desktop_format_candidate_paths(data_dir, target_config_path);
    autocompare_compare::read_effective_formats_toml_from_paths(&paths)
}

/// Rebuilds a desktop [`FormatPluginRegistry`] from `base` plus discovered config layers,
/// ensuring `target_config_path` is included in the overlay stack.
#[must_use]
pub fn reload_desktop_format_registry(
    base: &FormatPluginRegistry,
    data_dir: &Path,
    target_config_path: &Path,
) -> (FormatPluginRegistry, Vec<String>) {
    let paths = desktop_format_candidate_paths(data_dir, target_config_path);
    load_format_plugin_registry_from_paths_with_base(base, &paths)
}

/// Loads the desktop [`FormatPluginRegistry`] seeded with built-ins plus any discovered
/// `autocompare.formats.toml` rules under `data_dir`, app config dir, workspace cwd, or env.
#[must_use]
pub fn load_desktop_format_registry(data_dir: &Path) -> FormatPluginRegistry {
    let target = default_desktop_format_config_path(data_dir);
    let base = default_format_plugin_registry();
    let (reg, warnings) = reload_desktop_format_registry(&base, data_dir, &target);
    for warning in warnings {
        eprintln!("desktop: format config warning: {warning}");
    }
    reg
}

/// Loads the default desktop [`FormatPluginRegistry`] using [`default_desktop_data_dir`].
#[must_use]
pub fn load_default_desktop_format_registry() -> FormatPluginRegistry {
    load_desktop_format_registry(&default_desktop_data_dir())
}

/// Opens a persistent [`StorageBackend`] under `data_dir` (when `store-redb` is enabled)
/// and runs one-time migration from `data_dir` and optional `legacy_dir` (`sessions/*.json`
/// and `settings.json` → `.migrated`).
///
/// Migration runs strictly when the durable disk store opens successfully so
/// fallback to [`MemoryStore`] never renames legacy JSON files away.
#[must_use]
pub fn open_store_with_migration(
    data_dir: &Path,
    legacy_dir: Option<&Path>,
) -> Box<dyn StorageBackend> {
    #[cfg(all(feature = "store-redb", not(target_arch = "wasm32")))]
    {
        let db_path = data_dir.join("store.redb");
        match autocompare_store_redb::RedbStore::open_native(&db_path) {
            Ok(store) => {
                let mut roots: Vec<&Path> = vec![data_dir];
                if let Some(leg) = legacy_dir {
                    roots.push(leg);
                }
                match autocompare_sessions::migrate_legacy_roots_into_store(&roots, &store) {
                    Ok(rep) if rep.has_changes() => {
                        eprintln!(
                            "desktop: migrated {} legacy session(s) into '{}'",
                            rep.imported_sessions,
                            db_path.display()
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        eprintln!("desktop: legacy migration reported an error: {err}");
                    }
                }
                return Box::new(store);
            }
            Err(err) => {
                eprintln!(
                    "desktop: falling back to MemoryStore after opening '{}' failed: {err}",
                    db_path.display()
                );
            }
        }
    }
    #[cfg(not(all(feature = "store-redb", not(target_arch = "wasm32"))))]
    {
        let _ = (data_dir, legacy_dir);
    }
    Box::new(MemoryStore::new())
}

/// Opens the default desktop [`StorageBackend`] and performs one-time legacy JSON migration.
#[must_use]
pub fn open_default_store() -> Box<dyn StorageBackend> {
    let data_dir = default_desktop_data_dir();
    let legacy_dir = legacy_tmp_data_dir();
    open_store_with_migration(&data_dir, Some(&legacy_dir))
}

/// Full IPC command table (audit trail).
///
/// Every entry here MUST have a matching path in the
/// `tauri::generate_handler![...]` table below. The smoke check
/// (`cargo test`, registry audit) asserts the two lists agree.
pub const COMMANDS: &[&str] = &[
    // Wave 1A: text + folder
    "text_compare",
    "text_get_rows",
    "text_get_overview",
    "text_find",
    "text_copy_section",
    "text_save_side",
    "text_apply_edit",
    "text_apply_hunk",
    "text_restore_rows",
    "text_update_side",
    "stat_paths",
    "folder_compare",
    "folder_get_tree",
    "folder_cancel",
    "folder_copy_entry",
    "folder_delete_entry",
    // Wave 1B: hex + table
    "hex_compare",
    "hex_get_page",
    "hex_find",
    "hex_apply_edit",
    "hex_save_side",
    "table_compare",
    "table_get_page",
    "table_find",
    "table_apply_edit",
    "table_save_side",
    // Wave 1C: merge + sync
    "merge_text_plan",
    "merge_text_apply",
    "merge_folder_plan",
    "merge_folder_apply",
    "sync_plan",
    "sync_apply",
    // Wave 1D: media + session/settings/report + pluggable KV, comparator, grammar, VFS, & format sockets
    "picture_compare",
    "audio_compare",
    "session_list",
    "session_load",
    "session_save",
    "session_delete",
    "settings_get",
    "settings_set",
    "store_get",
    "store_put",
    "store_del",
    "store_list",
    "comparator_list",
    "comparator_run",
    "grammar_list",
    "grammar_resolve",
    "grammar_highlight_line",
    "vfs_schemes",
    "vfs_providers",
    "format_list",
    "format_convert",
    "format_save_config",
    "format_load_config",
    "report_export",
    "script_run",
    "sync_menu_states",
];

/// Starts the Tauri desktop shell with default configured plugin registries.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_with_all_plugins(
        open_default_store(),
        default_comparator_registry(),
        default_grammar_registry(),
    );
}

/// Starts the Tauri desktop shell using an explicitly injected [`StorageBackend`] plugin.
pub fn run_with_store(store: Box<dyn StorageBackend>) {
    run_with_all_plugins(
        store,
        default_comparator_registry(),
        default_grammar_registry(),
    );
}

/// Starts the Tauri desktop shell using explicitly injected [`StorageBackend`] and [`ComparatorRegistry`] plugins.
pub fn run_with_plugins(store: Box<dyn StorageBackend>, comparators: ComparatorRegistry) {
    run_with_all_plugins(store, comparators, default_grammar_registry());
}

/// Starts the Tauri desktop shell using explicitly injected storage, comparator, and grammar plugins.
pub fn run_with_all_plugins(
    store: Box<dyn StorageBackend>,
    comparators: ComparatorRegistry,
    grammars: GrammarRegistry,
) {
    run_with_state(AppState::with_all_plugins(store, comparators, grammars));
}

/// Starts the Tauri desktop shell using all five explicitly injected compile-time plugin registries.
pub fn run_with_registries(
    store: Box<dyn StorageBackend>,
    comparators: ComparatorRegistry,
    grammars: GrammarRegistry,
    vfs: VfsPluginRegistry,
    formats: FormatPluginRegistry,
) {
    run_with_state(AppState::with_registries(
        store,
        comparators,
        grammars,
        vfs,
        formats,
    ));
}

fn run_with_state(app_state: AppState) {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            use tauri::Manager;
            app.manage(app_state);
            match menu::build_menu(app.handle()) {
                Ok(menu) => {
                    let _ = app.set_menu(menu);
                }
                Err(err) => {
                    eprintln!("desktop: native menu unavailable, continuing: {err}");
                }
            }
            Ok(())
        })
        .on_menu_event(|app, event| {
            menu::handle_menu_event(app, event.id().0.as_str());
        })
        .invoke_handler(tauri::generate_handler![
            commands::text::text_compare,
            commands::text::text_get_rows,
            commands::text::text_get_overview,
            commands::text::text_find,
            commands::text::text_copy_section,
            commands::text::text_save_side,
            commands::text::text_apply_edit,
            commands::text::text_apply_hunk,
            commands::text::text_restore_rows,
            commands::text::text_update_side,
            commands::text::stat_paths,
            commands::folder::folder_compare,
            commands::folder::folder_get_tree,
            commands::folder::folder_cancel,
            commands::folder::folder_copy_entry,
            commands::folder::folder_delete_entry,
            commands::hex::hex_compare,
            commands::hex::hex_get_page,
            commands::hex::hex_find,
            commands::hex::hex_apply_edit,
            commands::hex::hex_save_side,
            commands::table::table_compare,
            commands::table::table_get_page,
            commands::table::table_find,
            commands::table::table_apply_edit,
            commands::table::table_save_side,
            commands::merge::merge_text_plan,
            commands::merge::merge_text_apply,
            commands::merge::merge_folder_plan,
            commands::merge::merge_folder_apply,
            commands::sync::sync_plan,
            commands::sync::sync_apply,
            commands::media::picture_compare,
            commands::media::audio_compare,
            commands::session::session_list,
            commands::session::session_load,
            commands::session::session_save,
            commands::session::session_delete,
            commands::session::settings_get,
            commands::session::settings_set,
            commands::session::store_get,
            commands::session::store_put,
            commands::session::store_del,
            commands::session::store_list,
            commands::comparator::comparator_list,
            commands::comparator::comparator_run,
            commands::grammar::grammar_list,
            commands::grammar::grammar_resolve,
            commands::grammar::grammar_highlight_line,
            commands::vfs_format::vfs_schemes,
            commands::vfs_format::vfs_providers,
            commands::vfs_format::format_list,
            commands::vfs_format::format_convert,
            commands::vfs_format::format_save_config,
            commands::vfs_format::format_load_config,
            commands::session::report_export,
            commands::script::script_run,
            menu::sync_menu_states,
        ]);

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(|_handle, _event| {});
        }
        Err(err) => {
            eprintln!("desktop: failed to build Tauri app: {err}");
        }
    }
}
