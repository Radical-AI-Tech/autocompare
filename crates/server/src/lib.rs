//! Localhost HTTP JSON-RPC + static asset server for `autocompare web`.
//!
//! Strictly binds `Ipv4Addr::LOCALHOST` (`127.0.0.1`) with a per-process
//! bearer token (`X-AutoCompare-Token`), holds an injected
//! `Box<dyn autocompare_store_api::StorageBackend>` plugin on [`ServerConfig`],
//! and delegates all HTTP/RPC parsing to [`http::handle_http_stream`] and
//! [`rpc::dispatch_rpc_with_store`].

#![forbid(unsafe_code)]

pub mod http;
pub mod rpc;

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use autocompare_compare::{
    FORMATS_TOML_FILENAME, FormatPluginRegistry, default_format_plugin_registry,
    load_format_plugin_registry_from_paths_with_base,
};
use autocompare_store_api::{MemoryStore, StorageBackend};

pub use http::{ServerConfig, SharedFormatRegistry, SharedStore, handle_http_stream};
pub use rpc::{
    MAX_RPC_BODY_BYTES, RpcRequest, RpcResponse, dispatch_rpc, dispatch_rpc_with_all_plugins,
    dispatch_rpc_with_plugins, dispatch_rpc_with_registries, dispatch_rpc_with_store,
};

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);
static ACTIVE_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
const MAX_CONCURRENT_CONNECTIONS: usize = 64;

/// Releases one [`ACTIVE_CONNECTIONS`] slot when the connection thread ends (even on panic).
struct ConnectionSlot;

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Legacy pre-`redb` temporary directory (`<tmp>/autocompare-desktop`) scanned once
/// during startup migration so existing saved sessions remain visible after upgrade.
#[must_use]
pub fn legacy_tmp_data_dir() -> PathBuf {
    std::env::temp_dir().join("autocompare-desktop")
}

/// Durable OS local application-data directory (`dirs::data_local_dir()/autocompare`),
/// overridable via `AUTOCOMPARE_DATA_DIR` for isolated CI / test runs.
#[must_use]
pub fn default_server_data_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_DATA_DIR")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    dirs::data_local_dir()
        .map(|d| d.join("autocompare"))
        .unwrap_or_else(legacy_tmp_data_dir)
}

/// Default persistent database path for `autocompare web` (`<app_data_dir>/store.redb`).
#[must_use]
pub fn default_server_store_path() -> PathBuf {
    default_server_data_dir().join("store.redb")
}

/// Returns the writable app config `autocompare.formats.toml` path targeted by `format_save_config`:
/// `AUTOCOMPARE_FORMATS_CONFIG` if set, `<AUTOCOMPARE_DATA_DIR>/autocompare.formats.toml` when
/// `AUTOCOMPARE_DATA_DIR` is active, else `<config_dir>/autocompare/autocompare.formats.toml`
/// (falling back to `<data_dir>/autocompare.formats.toml`).
#[must_use]
pub fn default_server_format_config_path(data_dir: &Path) -> PathBuf {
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

/// Collects candidate `autocompare.formats.toml` paths for `autocompare-server` in ascending
/// precedence order: `<data_dir>/autocompare.formats.toml`, `<config_dir>/autocompare/autocompare.formats.toml`,
/// and `AUTOCOMPARE_FORMATS_CONFIG`.
#[must_use]
pub fn discover_server_format_config_paths(data_dir: &Path) -> Vec<PathBuf> {
    let mut paths = vec![data_dir.join(FORMATS_TOML_FILENAME)];
    if let Some(cfg_root) = dirs::config_dir() {
        paths.push(cfg_root.join("autocompare").join(FORMATS_TOML_FILENAME));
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
pub fn server_format_candidate_paths(data_dir: &Path, target_config_path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![data_dir.join(FORMATS_TOML_FILENAME)];
    if let Some(cfg_root) = dirs::config_dir() {
        paths.push(cfg_root.join("autocompare").join(FORMATS_TOML_FILENAME));
    }
    paths.push(target_config_path.to_path_buf());
    if let Some(custom) = std::env::var_os("AUTOCOMPARE_FORMATS_CONFIG")
        && !custom.is_empty()
    {
        paths.push(PathBuf::from(custom));
    }
    paths
}

/// Reads the highest-precedence valid `autocompare.formats.toml` from server candidate paths.
#[must_use]
pub fn load_server_effective_formats_toml(
    data_dir: &Path,
    target_config_path: &Path,
) -> (Option<(PathBuf, String)>, Vec<String>) {
    let paths = server_format_candidate_paths(data_dir, target_config_path);
    autocompare_compare::read_effective_formats_toml_from_paths(&paths)
}

/// Rebuilds a server [`FormatPluginRegistry`] from `base` plus discovered config layers,
/// ensuring `target_config_path` is included in the overlay stack.
#[must_use]
pub fn reload_server_format_registry(
    base: &FormatPluginRegistry,
    data_dir: &Path,
    target_config_path: &Path,
) -> (FormatPluginRegistry, Vec<String>) {
    let paths = server_format_candidate_paths(data_dir, target_config_path);
    load_format_plugin_registry_from_paths_with_base(base, &paths)
}

/// Loads a [`FormatPluginRegistry`] seeded with built-ins plus any discovered `autocompare.formats.toml`
/// rules under `data_dir`, OS app config dir, or `AUTOCOMPARE_FORMATS_CONFIG`.
#[must_use]
pub fn load_server_format_registry(data_dir: &Path) -> FormatPluginRegistry {
    let target = default_server_format_config_path(data_dir);
    let base = default_format_plugin_registry();
    let (reg, warnings) = reload_server_format_registry(&base, data_dir, &target);
    for warning in warnings {
        eprintln!("server: format config warning: {warning}");
    }
    reg
}

/// Loads the default server [`FormatPluginRegistry`] using [`default_server_data_dir`].
#[must_use]
pub fn load_default_server_format_registry() -> FormatPluginRegistry {
    load_server_format_registry(&default_server_data_dir())
}

/// Opens a persistent [`StorageBackend`] under `data_dir` (when `store-redb` is enabled)
/// and runs one-time migration from `data_dir` and optional `legacy_dir`.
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
                if let Ok(rep) =
                    autocompare_sessions::migrate_legacy_roots_into_store(&roots, &store)
                    && rep.has_changes()
                {
                    eprintln!(
                        "server: migrated {} legacy session(s) into '{}'",
                        rep.imported_sessions,
                        db_path.display()
                    );
                }
                return Box::new(store);
            }
            Err(err) => {
                eprintln!(
                    "server: falling back to MemoryStore after opening '{}' failed: {err}",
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

/// Opens the default configured [`StorageBackend`] (`RedbStore` when `store-redb` is enabled,
/// falling back to [`MemoryStore`]) and performs one-time legacy JSON migration.
#[must_use]
pub fn open_default_store() -> Box<dyn StorageBackend> {
    let data_dir = default_server_data_dir();
    let legacy_dir = legacy_tmp_data_dir();
    open_store_with_migration(&data_dir, Some(&legacy_dir))
}

/// Generates a 256-bit per-process bearer token from the OS CSPRNG.
///
/// Falls back to a time/pid/counter mix only if the OS RNG is unavailable.
#[must_use]
pub fn generate_token() -> String {
    let mut bytes = [0_u8; 32];
    if getrandom::fill(&mut bytes).is_ok() {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        return format!("ac-{hex}");
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("ac-{pid:x}-{nanos:x}-{seq:x}")
}

/// Runs the HTTP JSON-RPC server on `127.0.0.1:<port>` until terminated.
///
/// # Errors
///
/// Returns an [`io::Error`] if binding the local TCP port fails.
pub fn serve_blocking(mut config: ServerConfig) -> io::Result<()> {
    if config.token.is_empty() {
        config.token = generate_token();
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port));
    let listener = TcpListener::bind(addr)?;
    let bound = listener.local_addr()?;
    config.port = bound.port();
    let shared_cfg = Arc::new(config);

    eprintln!("AutoCompare Web UI listening on http://{bound}/");
    eprintln!("RPC endpoint: http://{bound}/rpc");
    eprintln!("Session token: {}", shared_cfg.token);

    for incoming in listener.incoming() {
        let Ok(stream) = incoming else {
            continue;
        };
        // Bound the number of concurrent connection threads; excess clients are dropped.
        if ACTIVE_CONNECTIONS.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT_CONNECTIONS {
            ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
            drop(stream);
            continue;
        }
        let cfg_clone = Arc::clone(&shared_cfg);
        let spawned = thread::Builder::new()
            .name("autocompare-http".to_string())
            .spawn(move || {
                let _guard = ConnectionSlot;
                let _ = handle_connection(stream, &cfg_clone);
            });
        if spawned.is_err() {
            ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
        }
    }
    Ok(())
}

fn handle_connection(stream: TcpStream, cfg: &ServerConfig) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let writer = stream.try_clone()?;
    handle_http_stream(stream, writer, cfg)
}
