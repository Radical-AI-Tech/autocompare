import { describe, it, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  BufferedFileSink,
  SINK_BUFFER_LIMIT,
  clearBuffer,
  emitEvent,
  emitSpan,
  getBufferedRecords,
  getDropCount,
} from "../sink.ts";

describe("observability sink (batched ring + drop counter)", () => {
  beforeEach(() => {
    clearBuffer();
  });

  it("buffers spans oldest-first and clears with the drop counter", () => {
    assert.deepEqual(getBufferedRecords(), []);
    assert.equal(getDropCount(), 0);
    emitSpan({ kind: "span", op: "text.compare" });
    emitSpan({ kind: "span", op: "sync.apply" });
    const buffered = getBufferedRecords();
    assert.equal(buffered.length, 2);
    assert.equal(buffered[0]["op"], "text.compare");
    clearBuffer();
    assert.equal(getBufferedRecords().length, 0);
    assert.equal(getDropCount(), 0);
  });

  it("buffers events alongside spans", () => {
    emitEvent({ kind: "event", name: "ui.tab_dirty" });
    assert.equal(getBufferedRecords().length, 1);
    assert.equal(getBufferedRecords()[0]["kind"], "event");
  });

  it("drops oldest on ring overflow and counts every drop", () => {
    for (let i = 0; i < SINK_BUFFER_LIMIT + 5; i += 1) {
      emitSpan({ kind: "span", op: "text.compare", seq: i });
    }
    assert.equal(getBufferedRecords().length, SINK_BUFFER_LIMIT);
    assert.equal(getDropCount(), 5);
    // Oldest-first: the first surviving record is seq 5.
    assert.equal(getBufferedRecords()[0]["seq"], 5);
  });

  it("BufferedFileSink batches in memory and reports the flush", () => {
    const sink = new BufferedFileSink("/support/telemetry/test");
    assert.equal(sink.pendingCount(), 0);
    sink.write({ kind: "span", op: "text.compare" });
    sink.write({ kind: "span", op: "text.compare" });
    assert.equal(sink.pendingCount(), 2);
    const report = sink.flush();
    assert.equal(report.flushed, 2);
    assert.equal(sink.pendingCount(), 0);
  });
});
