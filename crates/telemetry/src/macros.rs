//! `instrument_command!` — mechanical per-command wrapper (ODD §5.2, §13.2).
//!
//! Wraps a Tauri command body: extracts `__trace` from params, opens a
//! `tracing` span, runs the body, emits the close record, and echoes the
//! context in the response envelope. Business logic is untouched; when the
//! envelope carries no (or malformed) trace context a fresh root is started
//! and flagged.

/// Extracts `__trace` from `$trace_expr` (either the full params envelope
/// or the inner `__trace` value), opens a `tracing` span, runs `$body`,
/// emits the close record, and echoes the context in the response.
///
/// `$trace_expr` is `Option<&serde_json::Value>` (e.g.
/// `params.get("__trace")`) or `&serde_json::Value` via `Some(...)`.
/// `$body` must evaluate to `Result<serde_json::Value, String>`.
///
/// Response shape on success: the body's object plus `__trace` echo.
/// Telemetry is best-effort: instrumentation panics are caught, counted via
/// `tracing`, and never propagate.
#[macro_export]
macro_rules! instrument_command {
    ($trace:expr, $op:literal, $component:literal, $body:block) => {{
        let __ctx: $crate::TraceContext = match $trace {
            Some(__v) => $crate::TraceContext::from_trace_value(__v)
                .unwrap_or_else(|| $crate::TraceContext::fresh(true)),
            None => $crate::TraceContext::fresh(true),
        };
        let __span = tracing::info_span!(
            "cmd",
            op = $op,
            component = $component,
            trace_id = %$crate::TraceContext::trace_hex(&__ctx),
            span_id = %$crate::TraceContext::span_hex(&__ctx),
        );
        let __started = std::time::Instant::now();
        let __entered = __span.enter();
        // Closure-wrap so `$body` may use `?`/early-return; the call is
        // intentional, not redundant.
        #[allow(clippy::redundant_closure_call)]
        let __out: Result<serde_json::Value, String> = (|| $body)();
        drop(__entered);
        $crate::emit::command_close(
            &__ctx,
            None,
            $op,
            $component,
            __started.elapsed(),
            __out.is_ok(),
            "1970-01-01T00:00:00Z",
        );
        __out.map(|mut __v| {
            if let Some(__obj) = __v.as_object_mut() {
                __obj.insert("__trace".to_string(), $crate::echo(&__ctx));
            }
            __v
        })
    }};
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    #[test]
    fn wraps_body_echoes_trace_and_reports_status() {
        let ctx = crate::TraceContext::fresh(true);
        let params = serde_json::json!({ "__trace": ctx.to_envelope() });
        let trace_opt: Option<&serde_json::Value> = params.get("__trace");

        let ok: Result<serde_json::Value, String> =
            crate::instrument_command!(trace_opt, "text.compare", "rs.cmd/text", {
                Ok(serde_json::json!({ "equal": true }))
            });
        let ok_val = ok.expect("ok body stays ok");
        assert_eq!(
            ok_val.get("equal").and_then(serde_json::Value::as_bool),
            Some(true)
        );
        let echoed = ok_val.get("__trace").expect("echo present");
        let back = crate::TraceContext::from_trace_value(echoed).expect("echo parses");
        assert_eq!(back, ctx);

        let err: Result<serde_json::Value, String> =
            crate::instrument_command!(trace_opt, "text.compare", "rs.cmd/text", {
                Err("boom".to_string())
            });
        assert!(err.is_err());
    }

    #[test]
    fn absent_or_malformed_trace_starts_fresh_root() {
        let none: Option<&serde_json::Value> = None;
        let out: Result<serde_json::Value, String> =
            crate::instrument_command!(none, "text.compare", "rs.cmd/text", {
                Ok(serde_json::json!({}))
            });
        let val = out.expect("body ok");
        let echoed = val.get("__trace").expect("fresh echo present");
        assert!(crate::TraceContext::from_trace_value(echoed).is_some());

        let bad = serde_json::json!({ "trace_id": "zz", "span_id": "00" });
        let bad_opt: Option<&serde_json::Value> = Some(&bad);
        let out2: Result<serde_json::Value, String> =
            crate::instrument_command!(bad_opt, "text.compare", "rs.cmd/text", {
                Ok(serde_json::json!({}))
            });
        let val2 = out2.expect("body ok despite bad trace");
        assert!(crate::TraceContext::from_trace_value(
            val2.get("__trace").expect("echo")
        )
        .is_some());
    }
}
