import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { computeVirtualWindow } from "../hooks/useVirtualRows.ts";
import { inferDropKind } from "../utils/dropKind.ts";
import { isMissingFixtureError } from "../utils/demoGuard.ts";
import { detectChangedPaths } from "../utils/fileWatch.ts";
import {
  extractSideLines,
  insertPastedText,
  joinWithNextLine,
  joinWithPreviousLine,
  replaceInLines,
  rowIndexToSideLineIndex,
  sideLineIndexToRowIndex,
  splitLineAt,
} from "../utils/textBuffer.ts";
import {
  DEFAULT_UNIMPORTANT_PRESETS,
  matchesUnderSessionRules,
  matchesWithReplacements,
  stripUnimportantText,
} from "../utils/textReplacements.ts";
import { resolveSyntaxLang, tokenizeLine } from "../utils/syntaxHighlight.ts";
import { addManualAnchor, applyManualAnchors } from "../utils/manualAlign.ts";
import {
  buildCsvDiffReport,
  buildHtmlDiffReport,
  buildMarkdownDiffReport,
  buildReport,
  buildUnifiedPatch,
} from "../utils/reportBuilder.ts";
import {
  asciiToHexQuery,
  decodeHexInspector,
  formatBytesAsAscii,
  formatBytesAsHex,
} from "../utils/hexInspector.ts";
import { normalizeFileWatchMode, sortSessionsWithPins, togglePinnedId } from "../utils/sessionPrefs.ts";
import { normalizeKeymapPreset, resolveKeymapAction } from "../utils/keymap.ts";
import {
  getComparator,
  inferComparatorForPaths,
  listComparators,
  registerComparator,
  resetComparatorRegistryForTests,
  resolveComparatorId,
} from "../plugins/registry.ts";
import {
  computeInMemoryDiffRows,
  computeLineDiffStatuses,
} from "../utils/inMemoryDiff.ts";
import {
  HOME_TAB,
  closeAllTabsInList,
  closeTabInList,
  closeTabsToRightInList,
  createHomeTab,
  isClosableTab,
  openTabInList,
  togglePinTabInList,
} from "../utils/tabModel.ts";
import {
  canonicalizeJson,
  diffStructuredValues,
  parseStructuredDocument,
} from "../utils/structuredDiff.ts";

describe("computeVirtualWindow", () => {
  it("computes bounded start/end/offset for 10,000 rows", () => {
    const win = computeVirtualWindow(10000, 21, 0, 630, 10);
    assert.equal(win.startIndex, 0);
    assert.equal(win.endIndex, 50);
    assert.equal(win.totalHeight, 210000);
    assert.equal(win.offsetTop, 0);
  });

  it("shifts window cleanly mid-scroll and clamps at bottom", () => {
    const mid = computeVirtualWindow(10000, 20, 4000, 400, 5);
    assert.equal(mid.startIndex, 195);
    assert.equal(mid.endIndex, 225);
    assert.equal(mid.offsetTop, 195 * 20);

    const end = computeVirtualWindow(100, 20, 5000, 400, 5);
    assert.equal(end.startIndex, 100);
    assert.equal(end.endIndex, 100);
  });

  it("handles empty or zero-height gracefully", () => {
    const empty = computeVirtualWindow(0, 21, 100, 600, 16);
    assert.equal(empty.startIndex, 0);
    assert.equal(empty.endIndex, 0);
    assert.equal(empty.totalHeight, 0);
  });
});

describe("inferDropKind", () => {
  it("routes files and directories to the matching comparison mode", () => {
    assert.equal(inferDropKind(["/tmp/data.csv"]), "table");
    assert.equal(inferDropKind(["/tmp/sheet.TSV"]), "table");
    assert.equal(inferDropKind(["/tmp/shot.png"]), "media");
    assert.equal(inferDropKind(["/tmp/clip.wav"]), "media");
    assert.equal(inferDropKind(["/tmp/app.wasm"]), "hex");
    assert.equal(inferDropKind(["/tmp/my-folder/"]), "folder");
    assert.equal(inferDropKind(["/tmp/folder_no_ext"]), "folder");
    assert.equal(inferDropKind(["/tmp/main.rs"]), "text");
  });
});

describe("isMissingFixtureError", () => {
  it("detects missing fixture errors while letting real errors surface", () => {
    assert.equal(isMissingFixtureError(new Error("No such file or directory (os error 2)")), true);
    assert.equal(isMissingFixtureError("ENOENT: file not found"), true);
    assert.equal(isMissingFixtureError(new Error("Permission denied")), false);
  });
});

describe("detectChangedPaths", () => {
  it("detects mtime or byte-size modifications and ignores unchanged or null stats", () => {
    const paths = ["/tmp/left.txt", "/tmp/right.txt"];
    const base = [
      { bytes: 100, mtimeUnix: 1700000000 },
      { bytes: 200, mtimeUnix: 1700000000 },
    ];
    assert.deepEqual(detectChangedPaths(paths, base, base), []);
    assert.deepEqual(
      detectChangedPaths(paths, base, [
        { bytes: 100, mtimeUnix: 1700000005 },
        { bytes: 200, mtimeUnix: 1700000000 },
      ]),
      ["/tmp/left.txt"],
    );
    assert.deepEqual(
      detectChangedPaths(paths, base, [
        { bytes: 100, mtimeUnix: 1700000000 },
        { bytes: 242, mtimeUnix: 1700000000 },
      ]),
      ["/tmp/right.txt"],
    );
    assert.deepEqual(detectChangedPaths(paths, base, [null, null]), []);
  });
});

describe("textBuffer notepad operations", () => {
  const sampleRows = [
    { index: 0, left: "alpha", right: "alpha" },
    { index: 1, left: "only-left", right: null },
    { index: 2, left: "beta", right: "BETA" },
  ];

  it("extracts side lines and maps row <-> side line indices across orphans", () => {
    assert.deepEqual(extractSideLines(sampleRows, "left"), ["alpha", "only-left", "beta"]);
    assert.deepEqual(extractSideLines(sampleRows, "right"), ["alpha", "BETA"]);
    assert.equal(rowIndexToSideLineIndex(sampleRows, 2, "right"), 1);
    assert.equal(rowIndexToSideLineIndex(sampleRows, 1, "right"), -1);
    assert.equal(sideLineIndexToRowIndex(sampleRows, 1, "right"), 2);
  });

  it("splits line on Enter and joins on Backspace/Delete", () => {
    const split = splitLineAt(["hello world", "next"], 0, 5);
    assert.deepEqual(split.lines, ["hello", " world", "next"]);
    assert.equal(split.nextLine, 1);
    assert.equal(split.nextCol, 0);

    const joinedPrev = joinWithPreviousLine(split.lines, 1);
    assert.deepEqual(joinedPrev.lines, ["hello world", "next"]);
    assert.equal(joinedPrev.nextLine, 0);
    assert.equal(joinedPrev.nextCol, 5);

    const joinedNext = joinWithNextLine(["foo", "bar", "baz"], 0);
    assert.deepEqual(joinedNext.lines, ["foobar", "baz"]);
    assert.equal(joinedNext.nextLine, 0);
    assert.equal(joinedNext.nextCol, 3);
  });

  it("handles multi-line paste cleanly", () => {
    const res = insertPastedText(["start end"], 0, 6, 6, "one\ntwo\nthree ");
    assert.deepEqual(res.lines, ["start one", "two", "three end"]);
    assert.equal(res.nextLine, 2);
    assert.equal(res.nextCol, 6);
  });
});

describe("matchesWithReplacements", () => {
  it("matches literal replacements respecting case sensitivity and enabled flag", () => {
    const rules = [
      { id: "1", left: "staging.example.com", right: "prod.example.com", regex: false, caseSensitive: false, enabled: true },
      { id: "2", left: "disabled", right: "ignored", regex: false, caseSensitive: false, enabled: false },
    ];
    assert.equal(
      matchesWithReplacements("https://STAGING.EXAMPLE.COM/api", "https://prod.example.com/api", rules),
      true,
    );
    assert.equal(matchesWithReplacements("disabled", "ignored", rules), false);
  });

  it("supports regex capture groups and safely ignores invalid regex", () => {
    const rules = [
      { id: "r1", left: "v(\\d+)\\.0", right: "release-$1", regex: true, caseSensitive: true, enabled: true },
      { id: "r2", left: "[invalid", right: "x", regex: true, caseSensitive: false, enabled: true },
    ];
    assert.equal(matchesWithReplacements("build v12.0 ok", "build release-12 ok", rules), true);
    assert.equal(matchesWithReplacements("build V12.0 ok", "build release-12 ok", rules), false);
  });
});

describe("unimportant text / grammar rules", () => {
  it("strips ISO timestamps and line comments cleanly", () => {
    const tsRule = { id: "ts", ...DEFAULT_UNIMPORTANT_PRESETS[0] };
    const commentRule = { id: "cm", ...DEFAULT_UNIMPORTANT_PRESETS[1] };
    assert.equal(
      stripUnimportantText("[2026-11-27T08:30:00Z] started // local", [tsRule, commentRule]),
      "[] started ",
    );
  });

  it("folds rows under minorEnabled + unimportant rules and combines with replacements", () => {
    const tsRule = { id: "ts", ...DEFAULT_UNIMPORTANT_PRESETS[0] };
    const repRule = {
      id: "rep",
      left: "staging",
      right: "prod",
      regex: false,
      caseSensitive: false,
      enabled: true,
    };
    // When minorEnabled is false, unimportant rules do not fold
    assert.equal(
      matchesUnderSessionRules(
        "2026-01-01 10:00:00 OK",
        "2026-11-27 12:34:56 OK",
        [tsRule],
        [],
        false,
      ),
      false,
    );
    // When minorEnabled is true, timestamp-only difference folds to equal
    assert.equal(
      matchesUnderSessionRules(
        "2026-01-01 10:00:00 OK",
        "2026-11-27 12:34:56 OK",
        [tsRule],
        [],
        true,
      ),
      true,
    );
    // Combined timestamp strip + staging->prod replacement
    assert.equal(
      matchesUnderSessionRules(
        "2026-01-01 10:00:00 host=staging",
        "2026-11-27 12:34:56 host=prod",
        [tsRule],
        [repRule],
        true,
      ),
      true,
    );
  });
});

describe("syntaxHighlight", () => {
  it("resolves format overrides and file extensions accurately", () => {
    assert.equal(resolveSyntaxLang("JSON", "file.txt"), "json");
    assert.equal(resolveSyntaxLang("Detected (Everything Else)", "/src/main.rs"), "code");
    assert.equal(resolveSyntaxLang("Detected (Everything Else)", "config.yaml"), "yaml");
    assert.equal(resolveSyntaxLang("Detected (Everything Else)", "notes.txt"), "plain");
  });

  it("tokenizes code and JSON lines without losing characters", () => {
    const line = "const count = 42; // answer";
    const tokens = tokenizeLine(line, "code");
    assert.equal(tokens.map((t) => line.slice(t.start, t.end)).join(""), line);
    assert.equal(tokens.some((t) => t.type === "keyword" && line.slice(t.start, t.end) === "const"), true);
    assert.equal(tokens.some((t) => t.type === "number" && line.slice(t.start, t.end) === "42"), true);
    assert.equal(tokens.some((t) => t.type === "comment"), true);

    const json = '  "port": 8080,';
    const jTokens = tokenizeLine(json, "json");
    assert.equal(jTokens.map((t) => json.slice(t.start, t.end)).join(""), json);
    assert.equal(jTokens.some((t) => t.type === "key"), true);
    assert.equal(jTokens.some((t) => t.type === "number"), true);
  });
});

describe("manualAlign", () => {
  it("prunes crossing anchors and pins anchored lines onto the same row", () => {
    const a1 = addManualAnchor([], { leftLineIdx: 1, rightLineIdx: 3 });
    const a2 = addManualAnchor(a1, { leftLineIdx: 2, rightLineIdx: 1 });
    assert.deepEqual(a2, [{ leftLineIdx: 2, rightLineIdx: 1 }]);

    const left = ["head", "foo", "target-A", "tail"];
    const right = ["head", "target-B", "tail"];
    const rows = applyManualAnchors(left, right, [{ leftLineIdx: 2, rightLineIdx: 1 }]);
    const pinned = rows.find((r) => r.left === "target-A" && r.right === "target-B");
    assert.ok(pinned, "anchored lines must be paired on the same row");
    assert.equal(pinned?.kind, "changed");
  });
});

describe("replaceInLines", () => {
  it("replaces all or single-line occurrences respecting matchCase", () => {
    const lines = ["Foo bar foo", "FOO baz"];
    const ci = replaceInLines(lines, "foo", "qux", { matchCase: false });
    assert.equal(ci.count, 3);
    assert.deepEqual(ci.lines, ["qux bar qux", "qux baz"]);

    const cs = replaceInLines(lines, "foo", "qux", { matchCase: true });
    assert.equal(cs.count, 1);
    assert.deepEqual(cs.lines, ["Foo bar qux", "FOO baz"]);

    const single = replaceInLines(lines, "foo", "qux", { matchCase: false, onlyLineIndex: 1 });
    assert.equal(single.count, 1);
    assert.deepEqual(single.lines, ["Foo bar foo", "qux baz"]);
  });
});

describe("reportBuilder", () => {
  const textInput = {
    kind: "text" as const,
    title: "main.ts diff",
    leftPath: "/src/main.ts",
    rightPath: "/src/main_new.ts",
    generatedAt: "2026-11-27T00:00:00Z",
    rows: [
      { index: 0, kind: "equal" as const, left: "const a = 1;", right: "const a = 1;", inline: [] },
      { index: 1, kind: "equal" as const, left: "const b = 2;", right: "const b = 2;", inline: [] },
      { index: 2, kind: "equal" as const, left: "const c = 3;", right: "const c = 3;", inline: [] },
      { index: 3, kind: "equal" as const, left: "const d = 4;", right: "const d = 4;", inline: [] },
      { index: 4, kind: "equal" as const, left: "const e = 5;", right: "const e = 5;", inline: [] },
      { index: 5, kind: "equal" as const, left: "const f = 6;", right: "const f = 6;", inline: [] },
      { index: 6, kind: "changed" as const, left: "return oldVal;", right: "return newVal;", inline: [] },
    ],
  };

  it("builds syntax-highlighted HTML with collapsible unchanged sections", () => {
    const html = buildHtmlDiffReport(textInput, { syntaxHighlight: true, collapseUnchanged: true });
    assert.ok(html.includes("<!DOCTYPE html>"));
    assert.ok(html.includes('class="tok-kw"'), "must syntax-highlight TypeScript keywords");
    assert.ok(html.includes('<details class="unchanged-group">'), "must collapse long equal runs");
    assert.ok(html.includes("Show 2 unchanged lines"));
  });

  it("builds standard unified patch hunks", () => {
    const patch = buildUnifiedPatch(textInput, 2);
    assert.ok(patch.startsWith("--- a//src/main.ts\n+++ b//src/main_new.ts\n"));
    assert.ok(patch.includes("@@ -5,3 +5,3 @@"));
    assert.ok(patch.includes("-return oldVal;\n+return newVal;"));
  });

  it("builds Markdown and RFC-4180 CSV diff reports for tables", () => {
    const tableInput = {
      kind: "table" as const,
      title: "prices.csv",
      leftPath: "left.csv",
      rightPath: "right.csv",
      page: {
        sessionId: "s1",
        startRow: 0,
        limit: 10,
        startCol: 0,
        colLimit: 10,
        headerL: ["Item", "Price"],
        headerR: ["Item", "Price"],
        rowsL: [["Apple, Red", "1.50"], ["Pear", "2.00"]],
        rowsR: [["Apple, Red", "1.75"], ["Pear", "2.00"]],
        totalRowsL: 2,
        totalRowsR: 2,
        totalCols: 2,
        truncated: false,
      },
    };
    const md = buildMarkdownDiffReport(tableInput, { diffsOnly: true });
    assert.ok(md.includes("| 1 | changed |"));
    assert.ok(!md.includes("| 2 | equal |"));

    const csv = buildCsvDiffReport(tableInput, { diffsOnly: true });
    assert.ok(csv.includes('1,changed,"Apple, Red",1.50,"Apple, Red",1.75'));
    assert.ok(!csv.includes("Pear"));

    const json = buildReport("json", tableInput);
    assert.ok(json.includes('"schemaVersion": 2'));
  });
});

describe("hexInspector", () => {
  it("converts ASCII/UTF-8 text to hex query and formats byte arrays", () => {
    assert.equal(asciiToHexQuery("Hi!"), "48 69 21");
    assert.equal(formatBytesAsHex([0x00, 0x41, 0xff]), "00 41 FF");
    assert.equal(formatBytesAsAscii([0x00, 0x41, 0x7e, 0xff]), ".A~.");
  });

  it("decodes little-endian and big-endian integers and float32", () => {
    const le = decodeHexInspector([0x00, 0x00, 0x80, 0x3f], true);
    assert.equal(le.uint8, 0);
    assert.equal(le.float32, "1");
    assert.equal(le.uint32, 0x3f800000);

    const be = decodeHexInspector([0x3f, 0x80, 0x00, 0x00], false);
    assert.equal(be.uint8, 0x3f);
    assert.equal(be.uint16, 0x3f80);
    assert.equal(be.float32, "1");
  });
});

describe("sessionPrefs", () => {
  it("toggles pinned session ids and floats pinned sessions to the top", () => {
    const p1 = togglePinnedId([], "s2");
    assert.deepEqual(p1, ["s2"]);
    const sorted = sortSessionsWithPins([{ id: "s1" }, { id: "s2" }, { id: "s3" }], p1);
    assert.deepEqual(sorted.map((s) => s.id), ["s2", "s1", "s3"]);
    assert.deepEqual(togglePinnedId(p1, "s2"), []);
    assert.equal(normalizeFileWatchMode("auto"), "auto");
    assert.equal(normalizeFileWatchMode("unknown"), "prompt");
  });
});

describe("keymap presets", () => {
  const mk = (key: string, mods?: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean }>) => ({
    key,
    ctrlKey: mods?.ctrlKey ?? false,
    metaKey: mods?.metaKey ?? false,
    altKey: mods?.altKey ?? false,
    shiftKey: mods?.shiftKey ?? false,
  });

  it("resolves Vim, Emacs, Beyond Compare, and Default navigation shortcuts", () => {
    assert.equal(normalizeKeymapPreset("vim"), "vim");
    assert.equal(normalizeKeymapPreset("weird"), "default");
    assert.equal(resolveKeymapAction(mk("j"), "vim"), "nextSection");
    assert.equal(resolveKeymapAction(mk("k"), "vim"), "prevSection");
    assert.equal(resolveKeymapAction(mk("/"), "vim"), "openFind");
    assert.equal(resolveKeymapAction(mk("n", { ctrlKey: true }), "emacs"), "nextSection");
    assert.equal(resolveKeymapAction(mk("s", { ctrlKey: true }), "emacs"), "openFind");
    assert.equal(resolveKeymapAction(mk("F7"), "bc"), "nextSection");
    assert.equal(resolveKeymapAction(mk("F7", { shiftKey: true }), "bc"), "prevSection");
  });
});

describe("ComparatorPluginRegistry", () => {
  it("registers plugins, matches extensions by priority, and resolves ids case-insensitively", () => {
    resetComparatorRegistryForTests();
    const Dummy = () => null;
    registerComparator({
      id: "table",
      title: "Table Compare",
      subtitle: "CSV",
      accent: "#059669",
      icon: Dummy,
      extensions: [".csv"],
      component: Dummy,
    });
    registerComparator({
      id: "structured",
      title: "JSON / YAML Diff",
      subtitle: "AST",
      accent: "#0d9488",
      icon: Dummy,
      extensions: [".json", ".yaml"],
      priority: 10,
      component: Dummy,
    });
    registerComparator({
      id: "folderMerge",
      title: "3-Way Folder Merge",
      subtitle: "Merge trees",
      accent: "#ea580c",
      icon: Dummy,
      component: Dummy,
    });
    registerComparator({
      id: "toml-xml",
      title: "TOML / XML Diff",
      subtitle: "Key paths",
      accent: "#0d9488",
      icon: Dummy,
      extensions: [".toml", ".xml"],
      priority: 15,
      component: Dummy,
    });
    assert.equal(listComparators().length, 4);
    assert.equal(getComparator("structured")?.title, "JSON / YAML Diff");
    assert.equal(inferComparatorForPaths(["/tmp/config.yaml"]), "structured");
    assert.equal(inferComparatorForPaths(["/tmp/cargo.toml"]), "toml-xml");
    assert.equal(inferComparatorForPaths(["/tmp/data.csv"]), "table");
    assert.equal(inferComparatorForPaths(["/tmp/my_folder/"]), "folder");
    assert.equal(resolveComparatorId("STRUCTURED"), "structured");
    assert.equal(resolveComparatorId("toml-xml"), "toml-xml");
    assert.equal(resolveComparatorId("foldermerge"), "folderMerge");
    assert.equal(resolveComparatorId("unknown"), "text");
  });
});

describe("structuredDiff (JSON & YAML AST)", () => {
  it("diffs JSON ignoring object key order and detects added/changed/typeChanged paths", () => {
    const l = parseStructuredDocument('{"b": 2, "a": 1, "nested": {"x": "hi"}}');
    const r = parseStructuredDocument('{"a": 1, "b": "2", "nested": {"x": "hi", "y": true}}');
    assert.equal(l.ok, true);
    assert.equal(r.ok, true);
    if (!l.ok || !r.ok) return;
    const nodes = diffStructuredValues(l.value, r.value);
    assert.equal(nodes.find((n) => n.path === "$.a")?.kind, "equal");
    assert.equal(nodes.find((n) => n.path === "$.b")?.kind, "typeChanged");
    assert.equal(nodes.find((n) => n.path === "$.nested.y")?.kind, "added");
    assert.ok(canonicalizeJson(l.value).indexOf('"a"') < canonicalizeJson(l.value).indexOf('"b"'));
  });

  it("parses YAML config documents and supports ignoreArrayOrder", () => {
    const l = parseStructuredDocument("service: api\ntags:\n  - alpha\n  - beta\n");
    const r = parseStructuredDocument("service: api\ntags:\n  - beta\n  - alpha\n");
    assert.equal(l.ok, true);
    assert.equal(r.ok, true);
    if (!l.ok || !r.ok) return;
    const strict = diffStructuredValues(l.value, r.value, { ignoreArrayOrder: false });
    assert.equal(strict.some((n) => n.kind === "changed"), true);
    const unordered = diffStructuredValues(l.value, r.value, { ignoreArrayOrder: true });
    assert.equal(unordered.every((n) => n.kind === "equal"), true);
  });
});

describe("mockAdapter media heatmap, MP3 tags, and xlsx sheets", () => {
  it("returns pixel-decoded heatmap fields for heatmap PNG fixtures and tag diffs for MP3 fixtures", async () => {
    const { mockInvoke } = await import("../../ipc/mockAdapter.ts");
    const pic = await mockInvoke<{
      pixelDecoded?: boolean;
      differingPixels?: number;
      totalPixels?: number;
      bbox?: [number, number, number, number];
      heatmapPngBase64?: string;
    }>("picture_compare", {
      left: "tools/parity-harness/fixtures/pic_heatmap_left.png",
      right: "tools/parity-harness/fixtures/pic_heatmap_right.png",
    });
    assert.equal(pic.pixelDecoded, true);
    assert.equal(pic.differingPixels, 64);
    assert.equal(pic.totalPixels, 1024);
    assert.deepEqual(pic.bbox, [10, 10, 17, 17]);
    assert.ok(pic.heatmapPngBase64 && pic.heatmapPngBase64.length > 20);

    const aud = await mockInvoke<{
      audioFormat?: string;
      tagDiffs?: Array<{ field: string; status: string }>;
    }>("audio_compare", {
      left: "tools/parity-harness/fixtures/aud_tags_left.mp3",
      right: "tools/parity-harness/fixtures/aud_tags_right.mp3",
    });
    assert.equal(aud.audioFormat, "MP3");
    assert.equal(aud.tagDiffs?.some((t) => t.field === "Title" && t.status === "different"), true);
  });

  it("returns workbook sheet names and switches sheets on .xlsx table_compare", async () => {
    const { mockInvoke } = await import("../../ipc/mockAdapter.ts");
    const s1 = await mockInvoke<{
      equal: boolean;
      leftSheets?: string[];
      activeSheet?: string;
      sessionId: string;
    }>("table_compare", {
      left: "tools/parity-harness/fixtures/workbook_left.xlsx",
      right: "tools/parity-harness/fixtures/workbook_right.xlsx",
      by_key: false,
      key_columns: [],
    });
    assert.equal(s1.equal, true);
    assert.deepEqual(s1.leftSheets, ["Summary", "Q1 Revenue"]);
    assert.equal(s1.activeSheet, "Summary");

    const s2 = await mockInvoke<{
      equal: boolean;
      diffRows: number;
      activeSheet?: string;
      sessionId: string;
    }>("table_compare", {
      left: "tools/parity-harness/fixtures/workbook_left.xlsx",
      right: "tools/parity-harness/fixtures/workbook_right.xlsx",
      by_key: false,
      key_columns: [],
      sheet: "Q1 Revenue",
    });
    assert.equal(s2.equal, false);
    assert.equal(s2.diffRows, 2);
    assert.equal(s2.activeSheet, "Q1 Revenue");

    const page = await mockInvoke<{ rowsR: string[][] }>("table_get_page", {
      session: s2.sessionId,
      start_row: 0,
      limit: 50,
      start_col: 0,
      col_limit: 20,
    });
    assert.equal(page.rowsR.some((r) => r[0] === "LATAM"), true);
  });

  it("executes script_run, populates text leftMeta/rightMeta, and orders mixed folder entries first", async () => {
    const { mockInvoke } = await import("../../ipc/mockAdapter.ts");
    const run = await mockInvoke<{ ok: boolean; stepsExecuted: number; dryRun: boolean }>("script_run", {
      script: "# test\nload a.txt b.txt\ncriteria ignore-space\ncompare\n",
      dry_run: true,
    });
    assert.equal(run.ok, true);
    assert.equal(run.stepsExecuted, 3);
    assert.equal(run.dryRun, true);

    const text = await mockInvoke<{ leftMeta?: { bytes?: number }; rightMeta?: { bytes?: number } }>("text_compare", {
      left: "tools/parity-harness/fixtures/t_left.txt",
      right: "tools/parity-harness/fixtures/t_right.txt",
    });
    assert.ok(text.leftMeta?.bytes && text.leftMeta.bytes > 0);
    assert.ok(text.rightMeta?.bytes && text.rightMeta.bytes > 0);

    const tree = await mockInvoke<{ entries: Array<{ left: unknown; right: unknown }> }>("folder_get_tree", {
      session: "mock-folder-1",
      start: 0,
      limit: 20,
      filter: "all",
    });
    assert.equal(tree.entries.some((e) => e.left !== null && e.right !== null), true);
  });
});

describe("tabModel (new empty home tabs)", () => {
  it("appends closable home tabs, replaces empty home tab on comparison pick, and protects pinned Home", () => {
    assert.equal(isClosableTab(HOME_TAB), false);

    const newHome1 = createHomeTab("home-1");
    assert.equal(newHome1.kind, "home");
    assert.equal(newHome1.title, "New Tab");
    assert.equal(isClosableTab(newHome1), true);

    const s1 = openTabInList([HOME_TAB], HOME_TAB.id, newHome1);
    assert.deepEqual(s1.tabs.map((t) => t.id), ["home", "home-1"]);
    assert.equal(s1.activeId, "home-1");

    // Clicking + again appends a second empty home tab instead of replacing the first
    const newHome2 = createHomeTab("home-2");
    const s2 = openTabInList(s1.tabs, s1.activeId, newHome2);
    assert.deepEqual(s2.tabs.map((t) => t.id), ["home", "home-1", "home-2"]);
    assert.equal(s2.activeId, "home-2");

    // Picking a comparison while on an empty home tab replaces it in place
    const textTab = { id: "text-1", kind: "text", title: "Text Compare", leftPath: "", rightPath: "", dirty: false };
    const s3 = openTabInList(s2.tabs, s2.activeId, textTab);
    assert.deepEqual(s3.tabs.map((t) => t.id), ["home", "home-1", "text-1"]);
    assert.equal(s3.activeId, "text-1");

    // Picking a comparison while on pinned Home appends a new tab (pinned Home stays intact)
    const folderTab = { id: "folder-1", kind: "folder", title: "Folder Compare", leftPath: "", rightPath: "", dirty: false };
    const s4 = openTabInList(s3.tabs, HOME_TAB.id, folderTab);
    assert.deepEqual(s4.tabs.map((t) => t.id), ["home", "home-1", "text-1", "folder-1"]);
    assert.equal(s4.activeId, "folder-1");

    // Closing an extra home tab succeeds and selects neighbor; closing pinned Home is a no-op
    const s5 = closeTabInList(s4.tabs, "home-1", "home-1");
    assert.deepEqual(s5.tabs.map((t) => t.id), ["home", "text-1", "folder-1"]);
    assert.equal(s5.activeId, "home");

    const s6 = closeTabInList(s5.tabs, "home", "home");
    assert.deepEqual(s6.tabs.map((t) => t.id), ["home", "text-1", "folder-1"]);
  });

  it("pins/unpins tabs grouped after Home and protects pinned tabs from bulk close", () => {
    const t1 = { id: "t1", kind: "text", title: "Text 1", leftPath: "", rightPath: "" };
    const t2 = { id: "t2", kind: "table", title: "Table 2", leftPath: "", rightPath: "" };
    const t3 = { id: "t3", kind: "media", title: "Media 3", leftPath: "", rightPath: "" };
    const initial = [HOME_TAB, t1, t2, t3];

    // Pinning t3 moves it right after Home
    const pinned1 = togglePinTabInList(initial, "t3");
    assert.deepEqual(pinned1.map((t) => t.id), ["home", "t3", "t1", "t2"]);
    assert.equal(pinned1[1].pinned, true);

    // Close tabs to the right of t1 closes t2 while keeping Home, t3 (pinned), and t1
    const afterRight = closeTabsToRightInList(pinned1, "t2", "t1");
    assert.deepEqual(afterRight.tabs.map((t) => t.id), ["home", "t3", "t1"]);
    assert.equal(afterRight.activeId, "t1");

    // Close all tabs keeps Home and pinned t3
    const afterAll = closeAllTabsInList(afterRight.tabs, "t1");
    assert.deepEqual(afterAll.tabs.map((t) => t.id), ["home", "t3"]);
    assert.equal(afterAll.activeId, "t3");

    // Unpinning t3 allows Close All to close it and fall back to Home
    const unpinned = togglePinTabInList(afterAll.tabs, "t3");
    assert.equal(unpinned[1].pinned, false);
    const empty = closeAllTabsInList(unpinned, "t3");
    assert.deepEqual(empty.tabs.map((t) => t.id), ["home"]);
    assert.equal(empty.activeId, "home");
  });
});

describe("sessionPrefs recent sessions MRU", () => {
  it("records, deduplicates, and removes recent sessions cleanly", async () => {
    const storeMap = new Map<string, string>();
    const prevWindow = (globalThis as { window?: unknown }).window;
    (globalThis as { window: unknown }).window = {
      localStorage: {
        getItem: (k: string) => storeMap.get(k) ?? null,
        setItem: (k: string, v: string) => { storeMap.set(k, v); },
        removeItem: (k: string) => { storeMap.delete(k); },
      },
      dispatchEvent: () => true,
    };
    try {
      const { loadRecentSessions, recordRecentSession, removeRecentSession } = await import(
        "../utils/sessionPrefs.ts"
      );
      recordRecentSession({ kind: "text", leftPath: "/a.txt", rightPath: "/b.txt", title: "a ↔ b" });
      recordRecentSession({ kind: "folder", leftPath: "/l", rightPath: "/r", title: "l ↔ r" });
      recordRecentSession({ kind: "text", leftPath: "/a.txt", rightPath: "/b.txt", title: "a ↔ b" });

      const list = loadRecentSessions();
      assert.equal(list.length, 2);
      assert.equal(list[0].kind, "text");
      assert.equal(list[1].kind, "folder");

      const afterRemove = removeRecentSession(list[0].id);
      assert.equal(afterRemove.length, 1);
      assert.equal(afterRemove[0].kind, "folder");
    } finally {
      (globalThis as { window: unknown }).window = prevWindow;
    }
  });
});

describe("tableCompareDemo", () => {
  it("resolves fallback candidate fixture paths and throws when all candidates fail", async () => {
    const { tableCompareDemo } = await import("../../ipc/table.ts");
    const calls: string[] = [];
    const res = await tableCompareDemo(
      false,
      [],
      undefined,
      [
        ["missing_left.csv", "missing_right.csv"],
        ["../../../tools/parity-harness/fixtures/tab_left.csv", "../../../tools/parity-harness/fixtures/tab_right.csv"],
      ],
      async (left, _right) => {
        calls.push(left);
        if (left.startsWith("missing")) throw new Error("ENOENT: missing");
        return {
          sessionId: "s-demo",
          leftRows: 2,
          rightRows: 2,
          leftCols: 2,
          rightCols: 2,
          equal: false,
          byKey: false,
          diffRows: 1,
          keyColumns: [],
        };
      },
    );
    assert.deepEqual(calls, ["missing_left.csv", "../../../tools/parity-harness/fixtures/tab_left.csv"]);
    assert.equal(res.left, "../../../tools/parity-harness/fixtures/tab_left.csv");
    assert.equal(res.summary.sessionId, "s-demo");

    await assert.rejects(
      () =>
        tableCompareDemo(
          false,
          [],
          undefined,
          [["missing_a.csv", "missing_b.csv"]],
          async () => {
            throw new Error("ENOENT: missing_a.csv");
          },
        ),
      /ENOENT: missing_a\.csv/,
    );
  });
});

describe("inMemoryDiff (instant notepad diff engine)", () => {
  it("computes aligned equal, changed (with inline spans), leftOnly, and rightOnly rows + line statuses", () => {
    const rows = computeInMemoryDiffRows(
      ["alpha", "beta old", "only-left", "omega"],
      ["alpha", "beta new", "omega", "only-right"],
    );
    assert.deepEqual(
      rows.map((r) => [r.kind, r.left, r.right]),
      [
        ["equal", "alpha", "alpha"],
        ["changed", "beta old", "beta new"],
        ["leftOnly", "only-left", null],
        ["equal", "omega", "omega"],
        ["rightOnly", null, "only-right"],
      ],
    );
    assert.equal(rows[1].inline.length, 1);
    assert.deepEqual(rows[1].inline[0], { aStart: 5, aEnd: 8, bStart: 5, bEnd: 8 });
    const statuses = computeLineDiffStatuses(rows);
    assert.equal(statuses.left.get(0), "equal");
    assert.equal(statuses.left.get(1), "changed");
    assert.equal(statuses.left.get(2), "leftOnly");
    assert.equal(statuses.right.get(3), "rightOnly");
  });
});
