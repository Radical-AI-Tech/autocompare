import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  childContext,
  fromTraceparent,
  generateSpanId,
  generateTraceId,
  isValidSpanId,
  isValidTraceId,
  newRootContext,
  parse,
  serialize,
  shouldKeep,
  toTraceparent,
} from "../context.ts";

const TRACE_ID_RE = /^[0-9a-f]{32}$/;
const SPAN_ID_RE = /^[0-9a-f]{16}$/;

describe("observability context (TraceContext JSON shape)", () => {
  it("generates canonical W3C-compatible ids", () => {
    assert.match(generateTraceId(), TRACE_ID_RE);
    assert.match(generateSpanId(), SPAN_ID_RE);
    assert.ok(isValidTraceId(generateTraceId()));
    assert.ok(isValidSpanId(generateSpanId()));
    assert.equal(isValidTraceId("xyz"), false);
    assert.equal(isValidSpanId("short"), false);
  });

  it("new root has null parent and default sampled=true", () => {
    const ctx = newRootContext();
    assert.match(ctx.trace_id, TRACE_ID_RE);
    assert.match(ctx.span_id, SPAN_ID_RE);
    assert.equal(ctx.parent_span_id, null);
    assert.equal(ctx.sampled, true);
    assert.equal(newRootContext({ sampled: false }).sampled, false);
  });

  it("serializes the Rust __trace envelope shape", () => {
    const ctx = newRootContext();
    const wire = serialize(ctx);
    assert.deepEqual(Object.keys(wire).sort(), [
      "sampled",
      "span_id",
      "trace_id",
    ]);
    // JSON round-trip (Tauri invoke params) preserves the shape.
    const back = parse(JSON.parse(JSON.stringify(wire)) as unknown);
    assert.ok(back !== null);
    assert.equal(back.trace_id, ctx.trace_id);
    assert.equal(back.span_id, ctx.span_id);
    assert.equal(back.sampled, ctx.sampled);
  });

  it("child context keeps trace, links parent, mints span id", () => {
    const root = newRootContext();
    const child = childContext(root);
    assert.equal(child.trace_id, root.trace_id);
    assert.equal(child.parent_span_id, root.span_id);
    assert.notEqual(child.span_id, root.span_id);
    assert.equal(child.sampled, root.sampled);
  });

  it("traceparent header round-trips the sampling flag", () => {
    const ctx = newRootContext({ sampled: true });
    const header = toTraceparent(ctx);
    assert.match(header, /^00-[0-9a-f]{32}-[0-9a-f]{16}-01$/);
    const back = fromTraceparent(header);
    assert.ok(back !== null);
    assert.equal(back.trace_id, ctx.trace_id);
    assert.equal(back.span_id, ctx.span_id);
    assert.equal(back.sampled, true);
    assert.equal(
      fromTraceparent(toTraceparent(newRootContext({ sampled: false })))
        ?.sampled,
      false,
    );
  });

  it("shouldKeep implements head-based sampling with error bypass", () => {
    const sampled = newRootContext({ sampled: true });
    const dropped = newRootContext({ sampled: false });
    assert.equal(shouldKeep(sampled, false), true);
    assert.equal(shouldKeep(dropped, false), false);
    assert.equal(shouldKeep(dropped, true), true);
  });
});
