//! ODD telemetry/v1 primitives (Phase 2).
//!
//! Wire format is snake_case everywhere. File contents, tokens and raw
//! paths must never be emitted — see [`redact`].

#![forbid(unsafe_code)]

pub mod context;
pub mod emit;
pub mod macros;
pub mod redact;
pub mod sample;
pub mod schema;
pub mod sink;

pub use context::TraceContext;
pub use sample::Sampling;
pub use sink::{BatchedJsonlSink, DatedJsonlSink, InMemorySink, JsonlFileSink, Sink};

/// Echo a trace context as a `__trace` envelope value (`traceparent` analog
/// for Tauri invoke params). Attached to every command response so the
/// caller can correlate (`$crate::instrument_command!` does this).
pub fn echo(ctx: &TraceContext) -> serde_json::Value {
    ctx.to_envelope()
}
