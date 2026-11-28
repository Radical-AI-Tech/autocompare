import { describe, it, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  countSpansByOp,
  latestErrorSpan,
  listRecentSpans,
} from "../query.ts";
import { clearBuffer, emitSpan, setConsoleSinkEnabled } from "../sink.ts";

function seed(): void {
  // Oldest → newest insertion order; queries return newest-first.
  emitSpan({
    kind: "span",
    op: "text.compare",
    status: "ok",
    trace_id: "aaaa",
    component: "rs.cmd/text",
  });
  emitSpan({
    kind: "span",
    op: "sync.apply",
    status: "error",
    trace_id: "bbbb",
    component: "rs.cmd/sync",
  });
  emitSpan({
    kind: "span",
    op: "text.compare",
    status: "error",
    trace_id: "aaaa",
    component: "rs.cmd/text",
  });
  emitSpan({ kind: "event", name: "ui.tab_dirty" });
}

describe("observability query (record-array stub)", () => {
  beforeEach(() => {
    setConsoleSinkEnabled(false);
    clearBuffer();
    seed();
  });

  it("lists spans newest-first and skips events", () => {
    const spans = listRecentSpans();
    assert.equal(spans.length, 3);
    assert.equal(spans[0]["trace_id"], "aaaa");
    assert.equal(spans[0]["status"], "error");
    assert.ok(spans.every((r) => r["kind"] === "span"));
  });

  it("filters by op, status, trace_id, and component", () => {
    assert.equal(listRecentSpans({ op: "text.compare" }).length, 2);
    assert.equal(listRecentSpans({ status: "error" }).length, 2);
    assert.equal(listRecentSpans({ trace_id: "bbbb" }).length, 1);
    assert.equal(
      listRecentSpans({ component: "rs.cmd/sync" }).length,
      1,
    );
    assert.equal(
      listRecentSpans({ op: "text.compare", status: "ok" }).length,
      1,
    );
  });

  it("honours the limit", () => {
    assert.equal(listRecentSpans({ limit: 1 }).length, 1);
  });

  it("latestErrorSpan prefers the newest error, optionally per trace", () => {
    assert.equal(latestErrorSpan()?.["trace_id"], "aaaa");
    assert.equal(latestErrorSpan("bbbb")?.["op"], "sync.apply");
    assert.equal(latestErrorSpan("nope"), null);
  });

  it("countSpansByOp tallies spans only", () => {
    assert.deepEqual(countSpansByOp(), {
      "text.compare": 2,
      "sync.apply": 1,
    });
  });
});
