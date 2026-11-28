//! Schema-version gate for telemetry/v1 records.
//!
//! Mirrors `telemetry/schema/v1/span.json` + `event.json` without a JSON
//! Schema validator dependency: every record the SDK builds must carry
//! `schema_version: 1`, snake_case wire fields, and W3C-shaped hex ids.
//! CI validates checked-in fixtures against the real schemas; these helpers
//! let Rust emitters self-check the same invariants in unit tests.

use serde_json::Value;

/// Wire schema version. Breaking changes bump this and keep the old
/// validator for one release (ODD §6 governance).
pub const SCHEMA_VERSION: u64 = 1;

/// Redaction level stamped on every span. `v1-default` = shape-only
/// summaries, never contents (ODD §11 security).
pub const REDACTION_DEFAULT: &str = "v1-default";

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validate a closed `span` record. Returns the list of violations
/// (empty = valid).
pub fn validate_span(record: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    if record.get("schema_version").and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
        problems.push("schema_version must be 1".to_string());
    }
    if record.get("kind").and_then(Value::as_str) != Some("span") {
        problems.push("kind must be \"span\"".to_string());
    }
    match record.get("trace_id").and_then(Value::as_str) {
        Some(s) if is_lower_hex(s, 32) => {}
        _ => problems.push("trace_id must be 32 lowercase hex".to_string()),
    }
    match record.get("span_id").and_then(Value::as_str) {
        Some(s) if is_lower_hex(s, 16) => {}
        _ => problems.push("span_id must be 16 lowercase hex".to_string()),
    }
    if let Some(Value::String(parent)) = record.get("parent_span_id") {
        if !is_lower_hex(parent, 16) {
            problems.push("parent_span_id must be 16 lowercase hex".to_string());
        }
    } else if record.get("parent_span_id").is_some() {
        problems.push("parent_span_id must be a string when present".to_string());
    }
    if record.get("op").and_then(Value::as_str).is_none_or(|s| s.is_empty()) {
        problems.push("op must be a non-empty string".to_string());
    }
    if record
        .get("component")
        .and_then(Value::as_str)
        .is_none_or(|s| !s.contains('.'))
    {
        problems.push("component must be a dotted layer path".to_string());
    }
    if record.get("started_at").and_then(Value::as_str).is_none() {
        problems.push("started_at must be an RFC-3339 string".to_string());
    }
    if record.get("duration_ns").and_then(Value::as_u64).is_none() {
        problems.push("duration_ns must be a u64".to_string());
    }
    if !matches!(record.get("status").and_then(Value::as_str), Some("ok" | "error")) {
        problems.push("status must be ok|error".to_string());
    }
    if record.get("attributes").and_then(Value::as_object).is_none() {
        problems.push("attributes must be an object".to_string());
    }
    if record.get("redaction").and_then(Value::as_str) != Some(REDACTION_DEFAULT) {
        problems.push("redaction must be v1-default".to_string());
    }
    problems
}

/// Validate an `event` record. Returns the list of violations.
pub fn validate_event(record: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    if record.get("schema_version").and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
        problems.push("schema_version must be 1".to_string());
    }
    if record.get("kind").and_then(Value::as_str) != Some("event") {
        problems.push("kind must be \"event\"".to_string());
    }
    if record.get("name").and_then(Value::as_str).is_none_or(|s| s.is_empty()) {
        problems.push("name must be a non-empty string".to_string());
    }
    match record.get("trace_id").and_then(Value::as_str) {
        Some(s) if is_hex(s, 32) => {}
        _ => problems.push("trace_id must be 32 hex".to_string()),
    }
    match record.get("span_id").and_then(Value::as_str) {
        Some(s) if is_hex(s, 16) => {}
        _ => problems.push("span_id must be 16 hex".to_string()),
    }
    if record.get("at").and_then(Value::as_str).is_none() {
        problems.push("at must be an RFC-3339 string".to_string());
    }
    if !matches!(
        record.get("severity").and_then(Value::as_str),
        Some("debug" | "info" | "warn" | "error")
    ) {
        problems.push("severity must be debug|info|warn|error".to_string());
    }
    problems
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{emit, TraceContext};

    #[test]
    fn accepts_sdk_built_span_and_event() {
        let ctx = TraceContext::fresh(true);
        let mut span = emit::Span::begin(
            &ctx,
            None,
            "text.compare",
            "rs.cmd/text",
            Some("s1"),
            Some("text"),
            "2026-11-28T00:00:00Z",
        );
        span.set_attr("hunks", serde_json::json!(6));
        let record = span.finish(true);
        assert!(validate_span(&record).is_empty());

        let event = emit::error_event(
            &ctx,
            "ipc.serde_error",
            "rs.compare/text",
            "bad field",
            "2026-11-28T00:00:00Z",
        );
        assert!(validate_event(&event).is_empty());
    }

    #[test]
    fn rejects_leaky_and_misshapen_records() {
        let bad = serde_json::json!({
            "schema_version": 1,
            "kind": "span",
            "trace_id": "not-hex",
            "span_id": "00",
            "op": "",
            "component": "nondotted",
            "status": "maybe",
        });
        let problems = validate_span(&bad);
        assert!(problems.len() >= 5, "expected several violations, got {problems:?}");

        let bad_event = serde_json::json!({
            "schema_version": 2,
            "kind": "event",
            "name": "",
            "trace_id": "zz",
            "span_id": "zz",
            "severity": "critical",
        });
        assert!(!validate_event(&bad_event).is_empty());
    }
}
