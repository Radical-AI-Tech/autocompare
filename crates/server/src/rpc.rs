//! JSON-RPC command dispatch for `autocompare-server`.
//!
//! Routes comparison commands to core engine crates and session/settings/KV/grammar
//! commands to the injected `&dyn autocompare_store_api::StorageBackend`,
//! `&autocompare_comparator_api::ComparatorRegistry`, and
//! `&autocompare_grammar_api::GrammarRegistry` plugins without referencing
//! any concrete storage implementation crate.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use autocompare_comparator_api::{ComparatorRegistry, CompareRequest, CompareVerdict};
use autocompare_compare::{
    AudioTolerance, FolderOptions, PictureOptions, SyncDirection, SyncOptions, TableOptions,
    TextOptions, compare_audio_uris_with_vfs, compare_binary_uris_with_vfs,
    compare_folder_uris_with_vfs, compare_picture_uris_with_vfs, compare_table_uris_with_vfs,
    compare_text_uris_with_vfs_and_formats, default_comparator_registry, plan_sync,
    read_vfs_or_local_file_bytes, save_formats_toml_file,
};
use autocompare_diff::{Op, default_grammar_registry};
use autocompare_format_api::FormatPluginRegistry;
use autocompare_grammar_api::{GrammarDescriptor, GrammarRegistry};
use autocompare_sessions::{
    AppSettings, CURRENT_SETTINGS_SCHEMA_VERSION, GrammarPreset, SessionDocument,
    delete_session_in, kv_del_in, kv_get_in, kv_list_in, kv_put_in, list_sessions_in,
    load_session_in, load_settings_in, save_session_in, save_settings_in,
};
use autocompare_store_api::{MemoryStore, StorageBackend};
use autocompare_vfs::default_vfs_plugin_registry;
use autocompare_vfs_api::VfsPluginRegistry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Maximum file/body read limit for RPC payloads (16 MiB).
pub const MAX_RPC_BODY_BYTES: usize = 16 * 1024 * 1024;

static NEXT_WEB_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// Incoming JSON-RPC request payload for `POST /rpc`.
#[derive(Debug, Clone, Deserialize)]
pub struct RpcRequest {
    /// Optional caller-supplied correlation identifier.
    #[serde(default)]
    pub id: Option<Value>,
    /// Command/method name matching Tauri IPC command conventions.
    pub method: String,
    /// JSON object of named parameters.
    #[serde(default)]
    pub params: Value,
}

/// Outgoing JSON-RPC response payload from `POST /rpc`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    /// Echoed correlation identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    /// `true` when the method completed without error.
    pub ok: bool,
    /// Successful JSON result payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Human-readable error message on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string parameter '{key}'"))
}

fn mint_web_session_id() -> String {
    let seq = NEXT_WEB_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("sess-{millis}-{seq}")
}

/// Stateless convenience dispatcher backed by an ephemeral [`MemoryStore`],
/// [`default_comparator_registry`], and [`default_grammar_registry`].
///
/// # Errors
///
/// Returns an error message string if parameters are missing or the operation fails.
pub fn dispatch_rpc(method: &str, params: &Value) -> Result<Value, String> {
    let store = MemoryStore::new();
    dispatch_rpc_with_store(method, params, &store)
}

/// Dispatches an RPC command using the caller-provided [`StorageBackend`] plugin
/// and built-in comparator/grammar registries.
///
/// # Errors
///
/// Returns an error message string if parameters are missing or the operation fails.
pub fn dispatch_rpc_with_store(
    method: &str,
    params: &Value,
    store: &dyn StorageBackend,
) -> Result<Value, String> {
    let comparators = default_comparator_registry();
    dispatch_rpc_with_plugins(method, params, store, &comparators)
}

/// Dispatches an RPC command using both injected [`StorageBackend`] and [`ComparatorRegistry`] plugins,
/// plus [`default_grammar_registry`].
///
/// # Errors
///
/// Returns an error message string if parameters are missing or the operation fails.
pub fn dispatch_rpc_with_plugins(
    method: &str,
    params: &Value,
    store: &dyn StorageBackend,
    comparators: &ComparatorRegistry,
) -> Result<Value, String> {
    let grammars = default_grammar_registry();
    dispatch_rpc_with_all_plugins(method, params, store, comparators, &grammars)
}

fn effective_rpc_grammars(base: &GrammarRegistry, store: &dyn StorageBackend) -> GrammarRegistry {
    let mut reg = base.clone();
    if let Ok(settings) = load_settings_in(store) {
        for preset in &settings.grammar_presets {
            let matches_existing = reg
                .descriptor_by_id(&preset.name)
                .is_some_and(|existing| &GrammarPreset::from_descriptor(existing) == preset);
            if !matches_existing {
                let _ = reg.register(preset.into_plugin());
            }
        }
    }
    reg
}

fn grammar_descriptor_json(d: GrammarDescriptor) -> Value {
    let comments: Vec<Value> = d
        .comments
        .into_iter()
        .map(|c| {
            json!({
                "linePrefix": c.line_prefix,
                "blockStart": c.block_start,
                "blockEnd": c.block_end,
                "nestedBlocks": c.nested_blocks,
            })
        })
        .collect();
    json!({
        "id": d.id,
        "title": d.title,
        "extensions": d.extensions,
        "syntaxFamily": d.syntax_family.as_str(),
        "uiHighlightLang": d.syntax_family.ui_highlight_lang(),
        "comments": comments,
        "keywords": d.keywords,
        "ignoreCase": d.ignore_case,
        "priority": d.priority,
    })
}

fn format_descriptors_json(reg: &FormatPluginRegistry) -> Vec<Value> {
    reg.descriptors()
        .into_iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "extensions": d.extensions,
                "kind": d.kind.as_str(),
                "grammarPreset": d.grammar_preset,
                "readOnly": d.read_only,
                "priority": d.priority,
            })
        })
        .collect()
}

fn req_toml_str(params: &Value) -> Result<&str, String> {
    params
        .get("toml")
        .or_else(|| params.get("tomlText"))
        .or_else(|| params.get("toml_text"))
        .or_else(|| params.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| "missing string parameter 'toml'".to_string())
}

/// Persists `autocompare.formats.toml` and hot-reloads the live [`crate::ServerConfig`] format registry.
///
/// # Errors
///
/// Returns an error message if `toml` is missing, malformed, or cannot be written.
pub(crate) fn dispatch_format_save_config_on_server(
    cfg: &crate::ServerConfig,
    params: &Value,
) -> Result<Value, String> {
    let toml = req_toml_str(params)?;
    let (rules_saved, reloaded, warnings) = cfg.save_and_reload_formats_toml(toml)?;
    Ok(json!({
        "configPath": cfg.format_config_path().display().to_string(),
        "rulesSaved": rules_saved,
        "formats": format_descriptors_json(&reloaded),
        "warnings": warnings,
    }))
}

pub(crate) fn dispatch_format_load_config_on_server(
    cfg: &crate::ServerConfig,
    _params: &Value,
) -> Result<Value, String> {
    let (source_path, toml, reloaded, warnings) = cfg.load_and_reload_formats_toml();
    let exists = source_path.is_some();
    Ok(json!({
        "configPath": cfg.format_config_path().display().to_string(),
        "sourcePath": source_path.map(|p| p.display().to_string()),
        "exists": exists,
        "toml": toml,
        "formats": format_descriptors_json(&reloaded),
        "warnings": warnings,
    }))
}

/// Dispatches an RPC command using injected [`StorageBackend`], [`ComparatorRegistry`],
/// and [`GrammarRegistry`] plugins alongside default VFS and format plugin registries.
///
/// # Errors
///
/// Returns an error message string if parameters are missing or the operation fails.
pub fn dispatch_rpc_with_all_plugins(
    method: &str,
    params: &Value,
    store: &dyn StorageBackend,
    comparators: &ComparatorRegistry,
    grammars: &GrammarRegistry,
) -> Result<Value, String> {
    let vfs = default_vfs_plugin_registry();
    let formats = crate::load_default_server_format_registry();
    dispatch_rpc_with_registries(method, params, store, comparators, grammars, &vfs, &formats)
}

/// Dispatches an RPC command using all five injected compile-time plugin registries
/// ([`StorageBackend`], [`ComparatorRegistry`], [`GrammarRegistry`], [`VfsPluginRegistry`],
/// and [`FormatPluginRegistry`]).
///
/// # Errors
///
/// Returns an error message string if parameters are missing or the operation fails.
pub fn dispatch_rpc_with_registries(
    method: &str,
    params: &Value,
    store: &dyn StorageBackend,
    comparators: &ComparatorRegistry,
    grammars: &GrammarRegistry,
    vfs: &VfsPluginRegistry,
    formats: &FormatPluginRegistry,
) -> Result<Value, String> {
    match method {
        "ping" | "health" => Ok(json!({
            "status": "ok",
            "transport": "http-rpc",
            "version": env!("CARGO_PKG_VERSION"),
        })),
        "vfs_schemes" => Ok(json!({ "schemes": vfs.schemes() })),
        "vfs_providers" => {
            let list: Vec<Value> = vfs
                .descriptors()
                .into_iter()
                .map(|d| {
                    json!({
                        "id": d.id,
                        "title": d.title,
                        "schemes": d.schemes,
                        "extensions": d.extensions,
                        "readOnly": d.read_only,
                        "priority": d.priority,
                    })
                })
                .collect();
            Ok(Value::Array(list))
        }
        "vfs_list_dir" => {
            let uri = req_str(params, "uri")?;
            let (fs_inst, subpath) = vfs.open_with_subpath(uri).map_err(|e| e.to_string())?;
            let entries = fs_inst.list_dir(&subpath).map_err(|e| e.to_string())?;
            let mapped: Vec<Value> = entries
                .into_iter()
                .map(|e| {
                    json!({
                        "name": e.name,
                        "path": e.path.as_str(),
                        "is_dir": e.meta.is_dir,
                        "len": e.meta.len,
                    })
                })
                .collect();
            Ok(json!({ "entries": mapped }))
        }
        "read_text_file" => {
            let path = req_str(params, "path")?;
            let (bytes, logical_path, _) =
                read_vfs_or_local_file_bytes(vfs, path, MAX_RPC_BODY_BYTES as u64)
                    .map_err(|e| e.to_string())?;
            let content = String::from_utf8_lossy(&bytes).into_owned();
            Ok(json!({ "path": path, "logical_path": logical_path, "content": content }))
        }
        "format_list" => Ok(Value::Array(format_descriptors_json(formats))),
        "format_convert" => {
            let path = req_str(params, "path")?;
            let content = req_str(params, "content")?;
            match formats.convert(path, content.as_bytes()) {
                Ok(Some(bytes)) => Ok(json!({
                    "converted": true,
                    "content": String::from_utf8_lossy(&bytes),
                })),
                Ok(None) => Ok(json!({
                    "converted": false,
                    "content": content,
                })),
                Err(e) => Err(e.to_string()),
            }
        }
        "format_save_config" => {
            let toml = req_toml_str(params)?;
            let data_dir = crate::default_server_data_dir();
            let target_path = params
                .get("configPath")
                .or_else(|| params.get("config_path"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| crate::default_server_format_config_path(&data_dir));
            let rules_saved = save_formats_toml_file(&target_path, toml)?;
            let (reloaded, warnings) =
                crate::reload_server_format_registry(formats, &data_dir, &target_path);
            Ok(json!({
                "configPath": target_path.display().to_string(),
                "rulesSaved": rules_saved,
                "formats": format_descriptors_json(&reloaded),
                "warnings": warnings,
            }))
        }
        "format_load_config" => {
            let data_dir = crate::default_server_data_dir();
            let target_path = params
                .get("configPath")
                .or_else(|| params.get("config_path"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| crate::default_server_format_config_path(&data_dir));
            let (loaded_opt, mut warnings) =
                crate::load_server_effective_formats_toml(&data_dir, &target_path);
            let (reloaded, reload_warnings) =
                crate::reload_server_format_registry(formats, &data_dir, &target_path);
            for w in reload_warnings {
                if !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            let exists = loaded_opt.is_some();
            let (source_path, toml) = match loaded_opt {
                Some((p, t)) => (Some(p.display().to_string()), t),
                None => (None, String::new()),
            };
            Ok(json!({
                "configPath": target_path.display().to_string(),
                "sourcePath": source_path,
                "exists": exists,
                "toml": toml,
                "formats": format_descriptors_json(&reloaded),
                "warnings": warnings,
            }))
        }
        "compare_text" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let opts = TextOptions {
                ignore_case: params
                    .get("ignore_case")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ignore_space_change: params
                    .get("ignore_space_change")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ignore_comments: params
                    .get("ignore_comments")
                    .or_else(|| params.get("ignoreComments"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                grammar_preset: params
                    .get("grammar")
                    .or_else(|| params.get("grammar_preset"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                convert_formats: params
                    .get("convert_formats")
                    .or_else(|| params.get("convertFormat"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ..Default::default()
            };
            let cmp = compare_text_uris_with_vfs_and_formats(vfs, formats, left, right, &opts)
                .map_err(|e| e.to_string())?;
            let equal = cmp
                .script
                .ops
                .iter()
                .all(|op| matches!(op, Op::Equal { .. }));
            Ok(json!({
                "left_lines": cmp.left_lines,
                "right_lines": cmp.right_lines,
                "left_count": cmp.left_lines.len(),
                "right_count": cmp.right_lines.len(),
                "equal": equal,
            }))
        }
        "compare_folders" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let opts = FolderOptions {
                content_compare: params
                    .get("content_compare")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                case_insensitive: params
                    .get("case_insensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                depth_limit: params
                    .get("depth_limit")
                    .and_then(Value::as_u64)
                    .and_then(|d| usize::try_from(d).ok())
                    .unwrap_or(32),
                masks: params
                    .get("masks")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                ..Default::default()
            };
            let cmp = compare_folder_uris_with_vfs(vfs, left, right, &opts, None)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(&cmp).map_err(|e| e.to_string())
        }
        "compare_table" | "table_compare" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let delimiter = params
                .get("delimiter")
                .and_then(Value::as_str)
                .and_then(|s| s.chars().next())
                .unwrap_or(',');
            let header = params
                .get("header")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let opts = TableOptions { delimiter, header };
            let cmp =
                compare_table_uris_with_vfs(vfs, left, right, &opts).map_err(|e| e.to_string())?;
            Ok(json!({
                "header_l": cmp.header_l,
                "header_r": cmp.header_r,
                "rows_l": cmp.rows_l,
                "rows_r": cmp.rows_r,
                "equal": cmp.script.ops.iter().all(|op| matches!(op, Op::Equal { .. })),
            }))
        }
        "compare_hex" | "hex_compare" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let max_hunks = params
                .get("max_hunks")
                .or_else(|| params.get("maxHunks"))
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(64);
            let cmp = compare_binary_uris_with_vfs(vfs, left, right, max_hunks)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(&cmp).map_err(|e| e.to_string())
        }
        "compare_picture" | "picture_compare" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let cmp = compare_picture_uris_with_vfs(vfs, left, right, &PictureOptions::default())
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "identical": cmp.diff.identical,
                "widthL": cmp.diff.width_l,
                "heightL": cmp.diff.height_l,
                "widthR": cmp.diff.width_r,
                "heightR": cmp.diff.height_r,
                "differing": cmp.diff.differing,
                "total": cmp.diff.total,
            }))
        }
        "compare_audio" | "audio_compare" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let amplitude_tolerance = params
                .get("tolerance")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.0);
            let cmp = compare_audio_uris_with_vfs(
                vfs,
                left,
                right,
                &AudioTolerance {
                    amplitude_tolerance,
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "identical": cmp.diff.identical,
                "configMismatch": cmp.diff.config_mismatch,
                "sampleRateL": cmp.diff.sample_rate_l,
                "sampleRateR": cmp.diff.sample_rate_r,
                "channelsL": cmp.diff.channels_l,
                "channelsR": cmp.diff.channels_r,
            }))
        }
        "plan_sync" => {
            let left = req_str(params, "left")?;
            let right = req_str(params, "right")?;
            let direction = match params
                .get("direction")
                .and_then(Value::as_str)
                .unwrap_or("l2r")
            {
                "r2l" | "right_to_left" => SyncDirection::RightToLeft,
                "newer" | "newer_wins" => SyncDirection::NewerWins,
                _ => SyncDirection::LeftToRight,
            };
            let prune = params
                .get("prune")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let opts = SyncOptions { direction, prune };
            let plan =
                plan_sync(Path::new(left), Path::new(right), &opts).map_err(|e| e.to_string())?;
            serde_json::to_value(&plan).map_err(|e| e.to_string())
        }
        // --- Pluggable StorageBackend RPC parity with Tauri IPC ---
        "session_list" => {
            let entries = list_sessions_in(store);
            serde_json::to_value(entries).map_err(|e| e.to_string())
        }
        "session_load" => {
            let id = req_str(params, "id")?;
            let doc = load_session_in(store, id).map_err(|e| e.to_string())?;
            serde_json::to_value(doc).map_err(|e| e.to_string())
        }
        "session_save" => {
            let raw_desc = params
                .get("descriptor")
                .ok_or_else(|| "missing object parameter 'descriptor'".to_string())?;
            let doc: SessionDocument =
                serde_json::from_value(raw_desc.clone()).map_err(|e| e.to_string())?;
            let id = mint_web_session_id();
            save_session_in(store, &id, &doc).map_err(|e| e.to_string())?;
            Ok(Value::String(id))
        }
        "session_delete" => {
            let id = req_str(params, "id")?;
            let removed = delete_session_in(store, id).map_err(|e| e.to_string())?;
            Ok(Value::Bool(removed))
        }
        "settings_get" => {
            let settings = load_settings_in(store).map_err(|e| e.to_string())?;
            serde_json::to_value(settings).map_err(|e| e.to_string())
        }
        "settings_set" => {
            let patch = params
                .get("patch")
                .ok_or_else(|| "missing object parameter 'patch'".to_string())?;
            let updated = apply_settings_patch_in(store, patch)?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        "store_get" => {
            let scope = req_str(params, "scope")?;
            let key = req_str(params, "key")?;
            let val = kv_get_in(store, scope, key).map_err(|e| e.to_string())?;
            serde_json::to_value(val).map_err(|e| e.to_string())
        }
        "store_put" => {
            let scope = req_str(params, "scope")?;
            let key = req_str(params, "key")?;
            let value = req_str(params, "value")?;
            kv_put_in(store, scope, key, value).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "store_del" => {
            let scope = req_str(params, "scope")?;
            let key = req_str(params, "key")?;
            kv_del_in(store, scope, key).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "store_list" => {
            let scope = req_str(params, "scope")?;
            let keys = kv_list_in(store, scope).map_err(|e| e.to_string())?;
            serde_json::to_value(keys).map_err(|e| e.to_string())
        }
        // --- Pluggable ComparatorRegistry RPC parity with Tauri IPC ---
        "comparator_list" => {
            let list: Vec<Value> = comparators
                .descriptors()
                .into_iter()
                .map(|d| {
                    let caps: Vec<&'static str> =
                        d.capabilities.into_iter().map(|c| c.as_str()).collect();
                    json!({
                        "id": d.id,
                        "title": d.title,
                        "subtitle": d.subtitle,
                        "extensions": d.extensions,
                        "priority": d.priority,
                        "capabilities": caps,
                    })
                })
                .collect();
            Ok(Value::Array(list))
        }
        "comparator_run" => {
            let left_path = params
                .get("leftPath")
                .or_else(|| params.get("left_path"))
                .or_else(|| params.get("left"))
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string parameter 'leftPath'".to_string())?
                .to_string();
            let right_path = params
                .get("rightPath")
                .or_else(|| params.get("right_path"))
                .or_else(|| params.get("right"))
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string parameter 'rightPath'".to_string())?
                .to_string();
            let base_path = params
                .get("basePath")
                .or_else(|| params.get("base_path"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let comparator_id = params
                .get("comparatorId")
                .or_else(|| params.get("comparator_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut options = BTreeMap::new();
            if let Some(obj) = params.get("options").and_then(Value::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        options.insert(k.clone(), s.to_string());
                    } else if let Some(b) = v.as_bool() {
                        options.insert(k.clone(), b.to_string());
                    } else if let Some(n) = v.as_i64() {
                        options.insert(k.clone(), n.to_string());
                    } else if let Some(n) = v.as_u64() {
                        options.insert(k.clone(), n.to_string());
                    }
                }
            }
            let req = CompareRequest {
                left_path,
                right_path,
                base_path,
                options,
            };
            let summary = match comparator_id {
                Some(id) => comparators.compare_by_id(id, &req),
                None => comparators.compare_auto(&req),
            }
            .map_err(|e| e.to_string())?;
            let verdict_str = summary.verdict.as_str();
            let reason = match &summary.verdict {
                CompareVerdict::Incomparable { reason } => Some(reason.clone()),
                _ => None,
            };
            let mut out = json!({
                "comparatorId": summary.comparator_id,
                "verdict": verdict_str,
                "leftCount": summary.left_count,
                "rightCount": summary.right_count,
                "diffCount": summary.diff_count,
                "details": summary.details,
            });
            if let (Some(r), Some(obj)) = (reason, out.as_object_mut()) {
                obj.insert("reason".to_string(), Value::String(r));
            }
            Ok(out)
        }
        // --- Pluggable GrammarRegistry RPC parity with Tauri IPC ---
        "grammar_list" => {
            let reg = effective_rpc_grammars(grammars, store);
            let list: Vec<Value> = reg
                .descriptors()
                .into_iter()
                .map(grammar_descriptor_json)
                .collect();
            Ok(Value::Array(list))
        }
        "grammar_resolve" => {
            let reg = effective_rpc_grammars(grammars, store);
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let preset_name = params
                .get("presetName")
                .or_else(|| params.get("preset_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
            let resolved = preset_name
                .and_then(|id| reg.get(id).map(|p| p.descriptor()))
                .or_else(|| path.and_then(|p| reg.resolve_for_path(p)))
                .or_else(|| reg.get("default").map(|p| p.descriptor()));
            match resolved {
                Some(desc) => Ok(grammar_descriptor_json(desc)),
                None => Ok(Value::Null),
            }
        }
        "grammar_highlight_line" => {
            let reg = effective_rpc_grammars(grammars, store);
            let line = req_str(params, "line")?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let preset_name = params
                .get("presetName")
                .or_else(|| params.get("preset_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
            let plugin_opt = preset_name
                .and_then(|id| reg.get(id))
                .or_else(|| path.and_then(|p| reg.plugin_for_path(p)))
                .or_else(|| reg.get("default"));
            let spans: Vec<Value> = match plugin_opt {
                Some(plugin) => plugin
                    .highlight_line(line)
                    .into_iter()
                    .map(|s| {
                        json!({
                            "start": s.start,
                            "end": s.end,
                            "kind": s.kind.as_str(),
                        })
                    })
                    .collect(),
                None => Vec::new(),
            };
            Ok(Value::Array(spans))
        }
        other => Err(format!("unknown RPC method '{other}'")),
    }
}

fn apply_settings_patch_in(
    store: &dyn StorageBackend,
    patch: &Value,
) -> Result<AppSettings, String> {
    let fields = patch
        .as_object()
        .ok_or_else(|| "settings patch must be a JSON object".to_string())?;
    let mut next = load_settings_in(store).map_err(|e| e.to_string())?;
    if next.locked {
        return Err("settings are locked against modification".to_string());
    }
    for (key, value) in fields {
        let type_error = |expected: &str| format!("settings key '{key}' must be {expected}");
        match key.as_str() {
            "theme" => {
                next.theme = value
                    .as_str()
                    .ok_or_else(|| type_error("a string"))?
                    .to_string();
            }
            "keymap" => {
                next.keymap = value
                    .as_str()
                    .ok_or_else(|| type_error("a string"))?
                    .to_string();
            }
            "grammar_preset_name" | "grammar_preset" | "grammar" => {
                next.grammar_preset_name = value
                    .as_str()
                    .ok_or_else(|| type_error("a string"))?
                    .to_string();
            }
            "grammar_presets" => {
                let presets: Vec<GrammarPreset> = serde_json::from_value(value.clone())
                    .map_err(|_| type_error("an array of GrammarPreset objects"))?;
                if presets.iter().any(|p| p.name.trim().is_empty()) {
                    return Err("grammar_presets entries must have a non-empty name".to_string());
                }
                next.grammar_presets = presets;
            }
            "font_family" => {
                next.font_family = if value.is_null() {
                    None
                } else {
                    Some(
                        value
                            .as_str()
                            .ok_or_else(|| type_error("a string or null"))?
                            .to_string(),
                    )
                };
            }
            "font_size" => {
                next.font_size = if value.is_null() {
                    None
                } else {
                    let n = value
                        .as_u64()
                        .ok_or_else(|| type_error("a number or null"))?;
                    Some(u32::try_from(n).map_err(|_| type_error("a number or null"))?)
                };
            }
            "tab_size" => {
                next.tab_size = if value.is_null() {
                    None
                } else {
                    let n = value
                        .as_u64()
                        .ok_or_else(|| type_error("a number or null"))?;
                    Some(u32::try_from(n).map_err(|_| type_error("a number or null"))?)
                };
            }
            "auto_save" => {
                next.auto_save = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
            }
            "show_line_numbers" => {
                next.show_line_numbers = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
            }
            "locked" => {
                next.locked = value.as_bool().ok_or_else(|| type_error("a boolean"))?;
            }
            "extra" => {
                let map = value.as_object().ok_or_else(|| type_error("an object"))?;
                let mut extra = HashMap::new();
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        extra.insert(k.clone(), s.to_string());
                    } else if let Some(n) = v.as_i64() {
                        extra.insert(k.clone(), n.to_string());
                    } else if let Some(n) = v.as_u64() {
                        extra.insert(k.clone(), n.to_string());
                    } else if let Some(b) = v.as_bool() {
                        extra.insert(k.clone(), b.to_string());
                    } else {
                        return Err(format!("settings key 'extra.{k}' must be a scalar"));
                    }
                }
                next.extra = extra;
            }
            "schema_version" => {
                let version = value.as_u64().ok_or_else(|| type_error("a number"))?;
                if version != u64::from(CURRENT_SETTINGS_SCHEMA_VERSION) {
                    return Err(format!("unsupported settings schema version {version}"));
                }
            }
            _ => return Err(format!("unknown settings key: '{key}'")),
        }
    }
    save_settings_in(store, &next).map_err(|e| e.to_string())?;
    Ok(next)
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
    use std::fs;

    #[test]
    fn dispatches_compare_text_table_folder_and_plan_sync() {
        let base =
            std::env::temp_dir().join(format!("autocompare_rpc_test_{}", std::process::id()));
        let left_dir = base.join("left");
        let right_dir = base.join("right");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&left_dir).expect("mkdir left");
        fs::create_dir_all(&right_dir).expect("mkdir right");

        let l_txt = left_dir.join("a.txt");
        let r_txt = right_dir.join("a.txt");
        fs::write(&l_txt, "hello\nworld\n").expect("write l_txt");
        fs::write(&r_txt, "hello\nrust\n").expect("write r_txt");

        let l_csv = left_dir.join("t.csv");
        let r_csv = right_dir.join("t.csv");
        fs::write(&l_csv, "id,name\n1,Alice\n").expect("write l_csv");
        fs::write(&r_csv, "id,name\n1,Alice\n").expect("write r_csv");

        let txt_res = dispatch_rpc(
            "compare_text",
            &json!({ "left": l_txt.to_string_lossy(), "right": r_txt.to_string_lossy() }),
        )
        .expect("compare_text");
        assert_eq!(txt_res.get("equal"), Some(&json!(false)));
        assert_eq!(txt_res.get("left_count"), Some(&json!(2)));

        let tbl_res = dispatch_rpc(
            "compare_table",
            &json!({ "left": l_csv.to_string_lossy(), "right": r_csv.to_string_lossy() }),
        )
        .expect("compare_table");
        assert_eq!(tbl_res.get("equal"), Some(&json!(true)));

        let fld_res = dispatch_rpc(
            "compare_folders",
            &json!({ "left": left_dir.to_string_lossy(), "right": right_dir.to_string_lossy() }),
        )
        .expect("compare_folders");
        assert!(fld_res.get("entries").and_then(Value::as_array).is_some());

        let sync_res = dispatch_rpc(
            "plan_sync",
            &json!({ "left": left_dir.to_string_lossy(), "right": right_dir.to_string_lossy(), "direction": "l2r" }),
        )
        .expect("plan_sync");
        assert!(sync_res.get("steps").and_then(Value::as_array).is_some());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dispatches_sessions_settings_and_kv_over_storage_backend() {
        let store: Box<dyn StorageBackend> = Box::new(MemoryStore::new());
        let saved_id = dispatch_rpc_with_store(
            "session_save",
            &json!({
                "descriptor": {
                    "schema_version": 1,
                    "name": "Web Session",
                    "active_tab_index": 0,
                    "locked": false,
                    "tabs": [{"id": "t1", "title": "Diff", "session_type": "text"}]
                }
            }),
            store.as_ref(),
        )
        .expect("session_save");
        let id_str = saved_id.as_str().expect("id string");

        let listed =
            dispatch_rpc_with_store("session_list", &json!({}), store.as_ref()).expect("list");
        assert_eq!(listed.as_array().expect("arr").len(), 1);

        let loaded =
            dispatch_rpc_with_store("session_load", &json!({ "id": id_str }), store.as_ref())
                .expect("load");
        assert_eq!(loaded.get("name"), Some(&json!("Web Session")));

        let updated = dispatch_rpc_with_store(
            "settings_set",
            &json!({ "patch": { "theme": "light", "tab_size": 2 } }),
            store.as_ref(),
        )
        .expect("settings_set");
        assert_eq!(updated.get("theme"), Some(&json!("light")));

        dispatch_rpc_with_store(
            "store_put",
            &json!({ "scope": "ephemeral", "key": "scroll", "value": "128" }),
            store.as_ref(),
        )
        .expect("store_put");
        let got = dispatch_rpc_with_store(
            "store_get",
            &json!({ "scope": "ephemeral", "key": "scroll" }),
            store.as_ref(),
        )
        .expect("store_get");
        assert_eq!(got, json!("128"));
    }

    #[test]
    fn dispatches_comparator_list_and_run_over_registry() {
        let list = dispatch_rpc("comparator_list", &json!({})).expect("comparator_list");
        let arr = list.as_array().expect("array");
        assert_eq!(arr.len(), 6);

        let base = std::env::temp_dir().join(format!("autocompare_cmp_rpc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("mkdir");
        let l = base.join("a.csv");
        let r = base.join("b.csv");
        fs::write(&l, "id,val\n1,10\n").expect("write l");
        fs::write(&r, "id,val\n1,20\n").expect("write r");

        let run = dispatch_rpc(
            "comparator_run",
            &json!({
                "leftPath": l.to_string_lossy(),
                "rightPath": r.to_string_lossy(),
            }),
        )
        .expect("comparator_run");
        assert_eq!(run.get("comparatorId"), Some(&json!("table")));
        assert_eq!(run.get("verdict"), Some(&json!("different")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dispatches_grammar_list_resolve_and_highlight_over_registry() {
        let list = dispatch_rpc("grammar_list", &json!({})).expect("grammar_list");
        let arr = list.as_array().expect("array");
        assert!(arr.len() >= 21);

        let resolved = dispatch_rpc("grammar_resolve", &json!({ "path": "/src/lib.rs" }))
            .expect("grammar_resolve");
        assert_eq!(resolved.get("id"), Some(&json!("rust")));
        assert_eq!(resolved.get("uiHighlightLang"), Some(&json!("code")));

        let spans = dispatch_rpc(
            "grammar_highlight_line",
            &json!({ "line": "pub fn run() // ok", "path": "lib.rs" }),
        )
        .expect("grammar_highlight_line");
        let span_arr = spans.as_array().expect("spans");
        assert!(
            span_arr
                .iter()
                .any(|s| s.get("kind") == Some(&json!("keyword")))
        );
        assert!(
            span_arr
                .iter()
                .any(|s| s.get("kind") == Some(&json!("comment")))
        );

        let store = MemoryStore::new();
        dispatch_rpc_with_store(
            "settings_set",
            &json!({
                "patch": {
                    "grammar_preset_name": "zig",
                    "grammar_presets": [{
                        "name": "zig",
                        "extensions": ["zig", "zon"],
                        "line_comment_prefix": "//",
                        "block_comment_start": null,
                        "block_comment_end": null,
                        "ignore_case": false,
                        "keywords": ["comptime", "errdefer"],
                        "nested_blocks": false
                    }]
                }
            }),
            &store,
        )
        .expect("settings_set custom grammar_presets");
        let zig_spans = dispatch_rpc_with_store(
            "grammar_highlight_line",
            &json!({ "line": "comptime var n = 1; // build", "path": "build.zig" }),
            &store,
        )
        .expect("zig highlight");
        let zig_arr = zig_spans.as_array().expect("zig spans");
        assert!(
            zig_arr
                .iter()
                .any(|s| s.get("kind") == Some(&json!("keyword")))
        );
        assert!(
            zig_arr
                .iter()
                .any(|s| s.get("kind") == Some(&json!("comment")))
        );
    }

    #[test]
    fn compare_text_and_read_text_file_stream_archive_uris_with_autoloaded_formats() {
        use autocompare_vfs::{VfsPath, create_tar_gz_archive, create_zip_archive};

        let dir =
            std::env::temp_dir().join(format!("autocompare_rpc_vfs_fmt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        // Auto-load a custom .arb canonical JSON rule from `data_dir/autocompare.formats.toml`
        let formats_toml = dir.join(autocompare_compare::FORMATS_TOML_FILENAME);
        fs::write(
            &formats_toml,
            "[[format]]\nname = \"ARB Bundle\"\nextensions = [\"arb\"]\nkind = \"canonical_json\"\ngrammar = \"json\"\nsort_keys = true\n",
        )
        .expect("write formats toml");
        let formats = crate::load_server_format_registry(&dir);
        let vfs = default_vfs_plugin_registry();
        let store = MemoryStore::new();
        let comparators = default_comparator_registry();
        let grammars = default_grammar_registry();

        let arb_vp = VfsPath::new("l10n/app_en.arb").expect("arb path");
        let zip_file = dir.join("left.zip");
        fs::write(
            &zip_file,
            create_zip_archive(&[(&arb_vp, br#"{"z": 9, "a": 1}"#)]).expect("zip"),
        )
        .expect("write zip");

        let tar_file = dir.join("right.tar.gz");
        fs::write(
            &tar_file,
            create_tar_gz_archive(&[(&arb_vp, b"{\n  \"a\": 1,\n  \"z\": 9\n}\n")]).expect("tar"),
        )
        .expect("write tar");

        let left_uri = format!("zip://{}#l10n/app_en.arb", zip_file.display());
        let right_uri = format!("tar://{}#l10n/app_en.arb", tar_file.display());

        let read_res = dispatch_rpc_with_registries(
            "read_text_file",
            &json!({ "path": left_uri }),
            &store,
            &comparators,
            &grammars,
            &vfs,
            &formats,
        )
        .expect("read_text_file from zip");
        assert_eq!(
            read_res.get("content"),
            Some(&json!("{\"z\": 9, \"a\": 1}"))
        );

        let raw_cmp = dispatch_rpc_with_registries(
            "compare_text",
            &json!({ "left": left_uri, "right": right_uri, "convert_formats": false }),
            &store,
            &comparators,
            &grammars,
            &vfs,
            &formats,
        )
        .expect("raw compare_text");
        assert_eq!(raw_cmp.get("equal"), Some(&json!(false)));

        let conv_cmp = dispatch_rpc_with_registries(
            "compare_text",
            &json!({ "left": left_uri, "right": right_uri, "convert_formats": true }),
            &store,
            &comparators,
            &grammars,
            &vfs,
            &formats,
        )
        .expect("converted compare_text");
        assert_eq!(conv_cmp.get("equal"), Some(&json!(true)));

        // Verify compare_table and compare_hex stream archive URIs through VfsPluginRegistry
        let csv_vp = VfsPath::new("data/items.csv").expect("csv vp");
        let bin_vp = VfsPath::new("bin/fw.bin").expect("bin vp");
        let arch_l = dir.join("tbl_l.zip");
        let arch_r = dir.join("tbl_r.tar.gz");
        fs::write(
            &arch_l,
            create_zip_archive(&[(&csv_vp, b"k,v\n1,10\n"), (&bin_vp, &[1, 2, 3, 4])])
                .expect("zip"),
        )
        .expect("write zip");
        fs::write(
            &arch_r,
            create_tar_gz_archive(&[(&csv_vp, b"k,v\n1,10\n"), (&bin_vp, &[1, 2, 9, 4])])
                .expect("tar"),
        )
        .expect("write tar");

        let tbl_vfs = dispatch_rpc_with_registries(
            "compare_table",
            &json!({
                "left": format!("zip://{}#data/items.csv", arch_l.display()),
                "right": format!("tar://{}#data/items.csv", arch_r.display()),
            }),
            &store,
            &comparators,
            &grammars,
            &vfs,
            &formats,
        )
        .expect("compare_table vfs");
        assert_eq!(tbl_vfs.get("equal"), Some(&json!(true)));

        let hex_vfs = dispatch_rpc_with_registries(
            "compare_hex",
            &json!({
                "left": format!("zip://{}#bin/fw.bin", arch_l.display()),
                "right": format!("tar://{}#bin/fw.bin", arch_r.display()),
            }),
            &store,
            &comparators,
            &grammars,
            &vfs,
            &formats,
        )
        .expect("compare_hex vfs");
        assert_eq!(hex_vfs.get("first_diff"), Some(&json!(2)));

        let _ = fs::remove_dir_all(&dir);
    }
}
