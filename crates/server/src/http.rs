//! Pure HTTP/1.1 request parser and router for `autocompare-server`.
//!
//! Operates on generic `Read`/`Write` streams so routing, token verification,
//! static asset serving, [`StorageBackend`], [`ComparatorRegistry`], and
//! [`GrammarRegistry`] RPC dispatch are unit-testable in memory without binding sockets.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use autocompare_comparator_api::ComparatorRegistry;
use autocompare_compare::{default_comparator_registry, default_format_plugin_registry};
use autocompare_diff::default_grammar_registry;
use autocompare_format_api::FormatPluginRegistry;
use autocompare_grammar_api::GrammarRegistry;
use autocompare_store_api::{MemoryStore, StorageBackend};
use autocompare_vfs::default_vfs_plugin_registry;
use autocompare_vfs_api::VfsPluginRegistry;
use serde_json::json;

use crate::rpc::{MAX_RPC_BODY_BYTES, RpcRequest, RpcResponse, dispatch_rpc_with_registries};

/// Cloneable, `Debug`-friendly handle wrapping an injected `Box<dyn StorageBackend>`.
#[derive(Clone)]
pub struct SharedStore(Arc<dyn StorageBackend>);

impl SharedStore {
    /// Wraps a boxed [`StorageBackend`] plugin into a shareable server handle.
    #[must_use]
    pub fn from_boxed(store: Box<dyn StorageBackend>) -> Self {
        Self(Arc::from(store))
    }

    /// Borrows the underlying [`StorageBackend`] trait object.
    #[must_use]
    pub fn as_backend(&self) -> &dyn StorageBackend {
        self.0.as_ref()
    }
}

impl Default for SharedStore {
    fn default() -> Self {
        Self::from_boxed(Box::new(MemoryStore::new()))
    }
}

impl fmt::Debug for SharedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedStore").finish_non_exhaustive()
    }
}

/// Configuration and builder for the local AutoCompare HTTP RPC server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Loopback bind address (`127.0.0.1` or `::1`).
    pub host: String,
    /// TCP port to bind (`0` lets the OS pick an ephemeral port).
    pub port: u16,
    /// Optional built frontend directory (`apps/desktop/dist`) to serve at `/`.
    pub dist_dir: Option<PathBuf>,
    /// Bearer token required in `X-AutoCompare-Token` for `POST /rpc`.
    pub token: String,
    /// Injected [`StorageBackend`] plugin (`MemoryStore` by default unless `.with_store(...)` is called).
    pub store: SharedStore,
    /// Injected [`ComparatorRegistry`] (`default_comparator_registry()` by default).
    pub comparators: ComparatorRegistry,
    /// Injected [`GrammarRegistry`] (`default_grammar_registry()` by default).
    pub grammars: GrammarRegistry,
    /// Injected [`VfsPluginRegistry`] (`default_vfs_plugin_registry()` by default).
    pub vfs: VfsPluginRegistry,
    /// Injected [`FormatPluginRegistry`] (`default_format_plugin_registry()` by default).
    pub formats: FormatPluginRegistry,
}

impl ServerConfig {
    /// Creates a new server configuration with an in-memory default store and built-in plugins.
    #[must_use]
    pub fn new(host: impl Into<String>, port: u16, token: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            dist_dir: None,
            token: token.into(),
            store: SharedStore::default(),
            comparators: default_comparator_registry(),
            grammars: default_grammar_registry(),
            vfs: default_vfs_plugin_registry(),
            formats: default_format_plugin_registry(),
        }
    }

    /// Injects a concrete [`StorageBackend`] plugin (`RedbStore`, `MemoryStore`, etc.).
    #[must_use]
    pub fn with_store(mut self, store: Box<dyn StorageBackend>) -> Self {
        self.store = SharedStore::from_boxed(store);
        self
    }

    /// Injects a custom [`ComparatorRegistry`] of `Box<dyn ComparatorPlugin>` engines.
    #[must_use]
    pub fn with_comparators(mut self, comparators: ComparatorRegistry) -> Self {
        self.comparators = comparators;
        self
    }

    /// Injects a custom [`GrammarRegistry`] of `Arc<dyn GrammarPlugin>` syntax presets.
    #[must_use]
    pub fn with_grammars(mut self, grammars: GrammarRegistry) -> Self {
        self.grammars = grammars;
        self
    }

    /// Injects a custom [`VfsPluginRegistry`] of `Box<dyn VfsPlugin>` URI providers.
    #[must_use]
    pub fn with_vfs(mut self, vfs: VfsPluginRegistry) -> Self {
        self.vfs = vfs;
        self
    }

    /// Injects a custom [`FormatPluginRegistry`] of `Box<dyn FormatConverterPlugin>` normalizers.
    #[must_use]
    pub fn with_formats(mut self, formats: FormatPluginRegistry) -> Self {
        self.formats = formats;
        self
    }

    /// Configures an optional static frontend directory to serve at `/`.
    #[must_use]
    pub fn with_dist_dir(mut self, dist_dir: Option<PathBuf>) -> Self {
        self.dist_dir = dist_dir;
        self
    }

    /// Borrows the active [`StorageBackend`] plugin.
    #[must_use]
    pub fn store(&self) -> &dyn StorageBackend {
        self.store.as_backend()
    }

    /// Borrows the active [`ComparatorRegistry`].
    #[must_use]
    pub const fn comparators(&self) -> &ComparatorRegistry {
        &self.comparators
    }

    /// Borrows the active [`GrammarRegistry`].
    #[must_use]
    pub const fn grammars(&self) -> &GrammarRegistry {
        &self.grammars
    }

    /// Borrows the active [`VfsPluginRegistry`].
    #[must_use]
    pub const fn vfs(&self) -> &VfsPluginRegistry {
        &self.vfs
    }

    /// Borrows the active [`FormatPluginRegistry`].
    #[must_use]
    pub const fn formats(&self) -> &FormatPluginRegistry {
        &self.formats
    }
}

/// Pure HTTP request processor operating over any `Read`/`Write` stream.
///
/// # Errors
///
/// Propagates underlying I/O errors.
pub fn handle_http_stream<R: Read, W: Write>(
    reader_src: R,
    mut writer: W,
    cfg: &ServerConfig,
) -> io::Result<()> {
    let mut reader = BufReader::new(reader_src);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if method == "GET" && path == "/health" {
        let body = json!({
            "status": "ok",
            "service": "autocompare-server",
            "transport": "http-rpc"
        })
        .to_string();
        return write_http_response(&mut writer, 200, "OK", "application/json", body.as_bytes());
    }

    if method == "GET" && path == "/rpc-config.json" {
        let body = json!({
            "url": "/rpc",
            "token": cfg.token
        })
        .to_string();
        return write_http_response(&mut writer, 200, "OK", "application/json", body.as_bytes());
    }

    if method == "POST" && path == "/rpc" {
        let provided = headers
            .get("x-autocompare-token")
            .map(String::as_str)
            .unwrap_or("");
        if provided != cfg.token {
            let err = RpcResponse {
                id: None,
                ok: false,
                result: None,
                error: Some("unauthorized: missing or invalid X-AutoCompare-Token".to_string()),
            };
            let body = serde_json::to_vec(&err).unwrap_or_default();
            return write_http_response(
                &mut writer,
                401,
                "Unauthorized",
                "application/json",
                &body,
            );
        }

        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if content_len > MAX_RPC_BODY_BYTES {
            let err = RpcResponse {
                id: None,
                ok: false,
                result: None,
                error: Some(format!("request body exceeds {MAX_RPC_BODY_BYTES} bytes")),
            };
            let body = serde_json::to_vec(&err).unwrap_or_default();
            return write_http_response(
                &mut writer,
                413,
                "Payload Too Large",
                "application/json",
                &body,
            );
        }

        let mut body_buf = vec![0_u8; content_len];
        reader.read_exact(&mut body_buf)?;

        let rpc_req: RpcRequest = match serde_json::from_slice(&body_buf) {
            Ok(req) => req,
            Err(e) => {
                let err = RpcResponse {
                    id: None,
                    ok: false,
                    result: None,
                    error: Some(format!("invalid RPC JSON: {e}")),
                };
                let body = serde_json::to_vec(&err).unwrap_or_default();
                return write_http_response(
                    &mut writer,
                    400,
                    "Bad Request",
                    "application/json",
                    &body,
                );
            }
        };

        let response = match dispatch_rpc_with_registries(
            &rpc_req.method,
            &rpc_req.params,
            cfg.store(),
            cfg.comparators(),
            cfg.grammars(),
            cfg.vfs(),
            cfg.formats(),
        ) {
            Ok(result) => RpcResponse {
                id: rpc_req.id,
                ok: true,
                result: Some(result),
                error: None,
            },
            Err(message) => RpcResponse {
                id: rpc_req.id,
                ok: false,
                result: None,
                error: Some(message),
            },
        };
        let payload = serde_json::to_vec(&response).unwrap_or_default();
        return write_http_response(&mut writer, 200, "OK", "application/json", &payload);
    }

    if method == "GET" {
        return serve_static(&mut writer, path, cfg);
    }

    write_http_response(
        &mut writer,
        405,
        "Method Not Allowed",
        "text/plain",
        b"Method Not Allowed",
    )
}

fn serve_static<W: Write>(writer: &mut W, url_path: &str, cfg: &ServerConfig) -> io::Result<()> {
    let Some(dist_root) = cfg.dist_dir.as_ref() else {
        let body = json!({
            "service": "autocompare-server",
            "message": "Pass --dist apps/desktop/dist to serve the web UI."
        })
        .to_string();
        return write_http_response(writer, 200, "OK", "application/json", body.as_bytes());
    };

    let rel = url_path.trim_start_matches('/');
    let rel_path = if rel.is_empty() { "index.html" } else { rel };
    if rel_path.contains("..") {
        return write_http_response(writer, 403, "Forbidden", "text/plain", b"Forbidden");
    }

    let candidate = dist_root.join(rel_path);
    let file_path = if candidate.is_file() {
        candidate
    } else {
        dist_root.join("index.html")
    };

    let Ok(canon_root) = fs::canonicalize(dist_root) else {
        return write_http_response(writer, 404, "Not Found", "text/plain", b"dist not found");
    };
    let Ok(canon_file) = fs::canonicalize(&file_path) else {
        return write_http_response(writer, 404, "Not Found", "text/plain", b"Not Found");
    };
    if !canon_file.starts_with(&canon_root) {
        return write_http_response(writer, 403, "Forbidden", "text/plain", b"Forbidden");
    }

    let bytes = match fs::read(&canon_file) {
        Ok(b) => b,
        Err(_) => return write_http_response(writer, 404, "Not Found", "text/plain", b"Not Found"),
    };

    let mime = content_type_for_path(&canon_file);
    write_http_response(writer, 200, "OK", mime, &bytes)
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn write_http_response<W: Write>(
    writer: &mut W,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    writer.write_all(header.as_bytes())?;
    writer.write_all(body)?;
    writer.flush()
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

    fn run_in_memory(cfg: &ServerConfig, request: &str) -> String {
        let mut out = Vec::new();
        handle_http_stream(Cursor::new(request.as_bytes()), &mut out, cfg).expect("handle");
        String::from_utf8(out).expect("utf8")
    }

    #[test]
    fn serves_health_enforces_token_and_persists_through_injected_store() {
        let cfg = ServerConfig::new("127.0.0.1", 0, "test-token-123")
            .with_store(Box::new(MemoryStore::new()));

        let health = run_in_memory(
            &cfg,
            "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(health.starts_with("HTTP/1.1 200 OK"));
        assert!(health.contains("\"status\":\"ok\""));

        let body = r#"{"method":"ping","params":{}}"#;
        let unauth = run_in_memory(
            &cfg,
            &format!(
                "POST /rpc HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized"));

        let put_body = r#"{"id":1,"method":"store_put","params":{"scope":"ui_prefs","key":"theme","value":"light"}}"#;
        let put_resp = run_in_memory(
            &cfg,
            &format!(
                "POST /rpc HTTP/1.1\r\nHost: localhost\r\nX-AutoCompare-Token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{put_body}",
                put_body.len()
            ),
        );
        assert!(put_resp.contains("\"ok\":true"));

        let get_body =
            r#"{"id":2,"method":"store_get","params":{"scope":"ui_prefs","key":"theme"}}"#;
        let get_resp = run_in_memory(
            &cfg,
            &format!(
                "POST /rpc HTTP/1.1\r\nHost: localhost\r\nX-AutoCompare-Token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{get_body}",
                get_body.len()
            ),
        );
        assert!(get_resp.contains("\"result\":\"light\""));

        let cmp_list = r#"{"id":3,"method":"comparator_list","params":{}}"#;
        let cmp_resp = run_in_memory(
            &cfg,
            &format!(
                "POST /rpc HTTP/1.1\r\nHost: localhost\r\nX-AutoCompare-Token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cmp_list}",
                cmp_list.len()
            ),
        );
        assert!(cmp_resp.contains("\"id\":\"table\""));

        let grm_list = r#"{"id":4,"method":"grammar_list","params":{}}"#;
        let grm_resp = run_in_memory(
            &cfg,
            &format!(
                "POST /rpc HTTP/1.1\r\nHost: localhost\r\nX-AutoCompare-Token: test-token-123\\r\\nContent-Length: {}\r\nConnection: close\r\n\r\n{grm_list}",
                grm_list.len()
            )
            .replace("\\r\\n", "\r\n"),
        );
        assert!(grm_resp.contains("\"id\":\"rust\""));
    }
}
