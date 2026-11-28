#![forbid(unsafe_code)]

//! Desktop telemetry lifecycle backed by `AsyncSink(DatedJsonlSink)`.
//!
//! Wraps [`autocompare_telemetry::sink::DatedJsonlSink`] inside a bounded
//! [`autocompare_telemetry::AsyncSink`] (`1024` records) so desktop lifecycle
//! and worker emissions never block UI or IPC threads on disk I/O.
//! Respects `AUTOCOMPARE_TELEMETRY=off` and flushes cleanly on `RunEvent::Exit`.

use std::path::PathBuf;
use std::sync::Arc;

use autocompare_telemetry::sink::{DatedJsonlSink, ymd_from_system_time};
use autocompare_telemetry::{AsyncSink, Sampling, Sink, TraceContext};

/// Default bounded channel capacity for the desktop background telemetry writer.
pub const DESKTOP_ASYNC_SINK_CAPACITY: usize = 1024;

/// Managed Tauri state owning the non-blocking desktop telemetry sink.
pub struct DesktopTelemetry {
    sink: Option<Arc<AsyncSink>>,
    session_ctx: TraceContext,
}

impl DesktopTelemetry {
    /// Initialize under the default support directory (`<data_dir>/autocompare/telemetry`
    /// or `/tmp/autocompare-telemetry` fallback), pruning expired daily folders.
    pub fn init_default() -> Self {
        let root = default_desktop_telemetry_root();
        Self::init_at(root)
    }

    /// Initialize under an explicit telemetry root directory (used by startup & tests).
    pub fn init_at(root: PathBuf) -> Self {
        let session_ctx = TraceContext::fresh(true);
        if !Sampling::enabled() {
            return Self { sink: None, session_ctx };
        }
        let dated = DatedJsonlSink::new(root);
        let _ = dated.prune();
        let async_sink = Arc::new(AsyncSink::new(dated, DESKTOP_ASYNC_SINK_CAPACITY));
        let instance = Self {
            sink: Some(async_sink),
            session_ctx,
        };
        instance.emit_lifecycle("app.started");
        instance
    }

    /// Emit a lightweight desktop lifecycle event (`app.started` / `app.shutdown`).
    pub fn emit_lifecycle(&self, name: &str) {
        let Some(sink) = self.sink.as_ref() else {
            return;
        };
        let now = iso_utc_now();
        let record = serde_json::json!({
            "schema_version": 1,
            "kind": "event",
            "name": name,
            "trace_id": self.session_ctx.to_envelope().get("trace_id").cloned().unwrap_or_default(),
            "span_id": self.session_ctx.to_envelope().get("span_id").cloned().unwrap_or_default(),
            "at": now,
            "severity": "info",
            "attributes": {
                "component": "rs.desktop/lifecycle",
            },
        });
        sink.emit(record);
    }

    /// Number of dropped telemetry records across channel overflow + I/O failures.
    pub fn dropped(&self) -> u64 {
        self.sink.as_ref().map_or(0, |s| s.dropped())
    }

    /// Flush all queued telemetry records to disk (called on graceful app exit).
    pub fn flush(&self) {
        if let Some(sink) = self.sink.as_ref() {
            sink.flush();
        }
    }

    /// Emit `app.shutdown` and flush before process termination.
    pub fn shutdown(&self) {
        self.emit_lifecycle("app.shutdown");
        self.flush();
    }
}

fn default_desktop_telemetry_root() -> PathBuf {
    if let Ok(custom) = std::env::var("AUTOCOMPARE_TELEMETRY_DIR")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("AutoCompare")
            .join("telemetry");
    }
    std::env::temp_dir().join("autocompare-telemetry")
}

fn iso_utc_now() -> String {
    let now = std::time::SystemTime::now();
    let ymd = ymd_from_system_time(now);
    let secs = now
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() % 86_400)
        .unwrap_or(0);
    let hh = secs / 3600;
    let mm = (secs % 3600) / 60;
    let ss = secs % 60;
    format!("{ymd}T{hh:02}:{mm:02}:{ss:02}Z")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use autocompare_telemetry::sink::DAILY_FILE_NAME;

    #[test]
    fn desktop_telemetry_emits_lifecycle_and_flushes_via_async_sink() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "ac-desktop-tel-{}-{nanos}",
            std::process::id()
        ));
        let tel = DesktopTelemetry::init_at(root.clone());
        tel.shutdown();
        assert_eq!(tel.dropped(), 0);

        let today = ymd_from_system_time(std::time::SystemTime::now());
        let file_path = root.join(today).join(DAILY_FILE_NAME);
        let content = std::fs::read_to_string(&file_path).expect("read desktop telemetry jsonl");
        assert!(content.contains("app.started"), "must record app.started");
        assert!(content.contains("app.shutdown"), "must record app.shutdown");

        let _ = std::fs::remove_dir_all(&root);
    }
}
