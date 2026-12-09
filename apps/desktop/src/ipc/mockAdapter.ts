import {
  getGrammarPreset,
  hydrateClientGrammarFromSettings,
  listGrammarPresets,
  resolveGrammarForPath,
} from "./grammars.ts";
import type { HexPage, HexSummary } from "./hex";
import type { FolderMergeApplyReport, TextMergeApplyReport, TextMergePlan, TreeMergePlan, TreeMergeStep } from "./merge";
import type { AppSettings, SessionDocument } from "./session";
import { tokenizeLine } from "../v2/utils/syntaxHighlight.ts";

/**
 * Fixture-mock IPC adapter for browser / Playwright / `VITE_MOCK_IPC=1` runs.
 *
 * Lazy-imported by `client.ts` only when running outside Tauri or with
 * `VITE_MOCK_IPC=1`, so production Tauri bundles keep this out of the main
 * entry chunk.
 */

// ---------------------------------------------------------------------------
// Wave 4A: real engine-shaped fixtures for the mock branch ONLY.
//
// `dumped.json` is committed real output of
// `src-tauri/examples/dump_fixtures.rs` (real `text_compare` /
// `folder_compare` / `table_compare` engine calls over built-in inputs).
// It is lazy-loaded here so production bundles never execute this path,
// and the mock honors `(offset, limit)` paging exactly like the Rust
// handlers (out-of-range start yields an empty window, never an error).
// Unknown commands keep the pre-4A empty-fixture behavior (`[]`).
// ---------------------------------------------------------------------------

interface DumpedTextRow {
  readonly index: number;
  readonly kind: string;
  readonly left: string | null;
  readonly right: string | null;
  readonly inline?: readonly unknown[];
}

interface DumpedFolderSide {
  readonly size: number;
  readonly modifiedMs: number | null;
}

interface DumpedFolderNode {
  readonly relPath: string;
  readonly isDir: boolean;
  readonly left: DumpedFolderSide | null;
  readonly right: DumpedFolderSide | null;
  readonly status: string;
}

interface DumpedTableCells {
  readonly header: readonly string[];
  readonly headerR: readonly string[];
  readonly rowsL: ReadonlyArray<readonly string[]>;
  readonly rowsR: ReadonlyArray<readonly string[]>;
  readonly totalRowsL: number;
  readonly totalRowsR: number;
  readonly totalCols: number;
  readonly leftCols: number;
  readonly rightCols: number;
  readonly equal: boolean;
}

interface DumpedFixture {
  readonly textRows: readonly DumpedTextRow[];
  readonly folderNodes: readonly DumpedFolderNode[];
  readonly tableCells: DumpedTableCells;
}

let dumpedCache: Promise<DumpedFixture | null> | null = null;

function loadDumped(): Promise<DumpedFixture | null> {
  if (dumpedCache === null) {
    dumpedCache = import("../../e2e/helpers/dumped.json").then(
      (mod) => (mod as unknown as { default: DumpedFixture }).default,
      async () => {
        try {
          if (typeof process !== "undefined" && process.versions?.node) {
            const fsMod = await import(/* @vite-ignore */ ["node", "fs"].join(":"));
            const urlMod = await import(/* @vite-ignore */ ["node", "url"].join(":"));
            const pathMod = await import(/* @vite-ignore */ ["node", "path"].join(":"));
            const here = pathMod.dirname(urlMod.fileURLToPath(import.meta.url));
            const jsonPath = pathMod.resolve(here, "../../e2e/helpers/dumped.json");
            if (fsMod.existsSync(jsonPath)) {
              return JSON.parse(fsMod.readFileSync(jsonPath, "utf8")) as DumpedFixture;
            }
          }
        } catch {
          // ignore
        }
        return null;
      },
    );
  }
  return dumpedCache;
}

function numArg(args: Record<string, unknown>, names: readonly string[], fallback: number): number {
  for (const name of names) {
    const value = args[name];
    if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
      return Math.floor(value);
    }
  }
  return fallback;
}

function strArg(args: Record<string, unknown>, names: readonly string[], fallback: string): string {
  for (const name of names) {
    const value = args[name];
    if (typeof value === "string") return value;
  }
  return fallback;
}

const MOCK_SESSIONS_KEY = "autocompare:mockSessionStore:v1";
const MOCK_SESSION_SEQ_KEY = "autocompare:mockSessionSeq:v1";

let mockAppSettings: AppSettings = {
  schema_version: 1,
  theme: "dark",
  keymap: "default",
  grammar_preset_name: "default",
  grammar_presets: [
    {
      name: "default",
      extensions: [],
      line_comment_prefix: null,
      block_comment_start: null,
      block_comment_end: null,
      ignore_case: false,
    },
  ],
  font_family: null,
  font_size: 13,
  tab_size: 4,
  auto_save: false,
  show_line_numbers: true,
  locked: false,
  extra: {},
};

function mockSessionStoreRead(): Record<string, SessionDocument> {
  try {
    if (typeof window === "undefined" || !window.localStorage) return {};
    const raw = window.localStorage.getItem(MOCK_SESSIONS_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return parsed as Record<string, SessionDocument>;
  } catch {
    return {};
  }
}

function mockSessionStoreWrite(next: Record<string, SessionDocument>): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(MOCK_SESSIONS_KEY, JSON.stringify(next));
  } catch {
    // Storage unavailable: sessions stay memory-only, like a backend
    // whose disk write failed. Never throws into the UI.
  }
}

function mockSessionStoreMint(): string {
  let seq = 1;
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      seq = Number(window.localStorage.getItem(MOCK_SESSION_SEQ_KEY) ?? "1") || 1;
      window.localStorage.setItem(MOCK_SESSION_SEQ_KEY, String(seq + 1));
    }
  } catch {
    seq = 1;
  }
  return `sess-mock-${Date.now()}-${seq}`;
}

// Wave-165: mock file-mask support (mock branch ONLY). Mirrors the engine
// grammar (`parse_file_masks` in `crates/compare/src/folder.rs`):
// semicolon list, `*`/`?` wildcards, `-` prefix = exclude, matched
// against the file name and the `/`-separated relPath. Directories always
// pass so masked trees stay walkable. Masks apply at compare time, before
// the status filter, exactly like the Rust handlers.
let mockFolderMasks: string | null = null;
let mockActiveXlsxSheet = "Summary";

function mockGlobToRegExp(glob: string): RegExp {
  let out = "^";
  for (const ch of glob) {
    if (ch === "*") out += ".*";
    else if (ch === "?") out += ".";
    else out += ch.replace(/[.*+?^${}()|[\]\\]/, "\\$&");
  }
  return new RegExp(`${out}$`);
}

interface MockMasks {
  readonly includes: readonly RegExp[];
  readonly excludes: readonly RegExp[];
}

function parseMockMasks(raw: unknown): MockMasks {
  const includes: RegExp[] = [];
  const excludes: RegExp[] = [];
  if (typeof raw !== "string") return { includes, excludes };
  for (const item of raw.split(";")) {
    const trimmed = item.trim();
    if (trimmed === "" || trimmed === "-") continue;
    if (trimmed.startsWith("-")) {
      const pattern = trimmed.slice(1).trim();
      if (pattern !== "") excludes.push(mockGlobToRegExp(pattern));
    } else {
      includes.push(mockGlobToRegExp(trimmed));
    }
  }
  return { includes, excludes };
}

function mockMasksAllow(parsed: MockMasks, relPath: string, isDir: boolean): boolean {
  if (isDir) return true;
  if (parsed.includes.length === 0 && parsed.excludes.length === 0) return true;
  const fileName = relPath.split("/").pop() ?? relPath;
  if (parsed.excludes.some((re) => re.test(fileName) || re.test(relPath))) return false;
  if (parsed.includes.length === 0) return true;
  return parsed.includes.some((re) => re.test(fileName) || re.test(relPath));
}
// Wave-66V mock edit overlay: `text_apply_edit` patches served rows so
// edit + re-compare wiring is provable without the Rust backend. Cleared
// on reload (module state, never localStorage).
const mockTextEdits = new Map<number, { left?: string | null; right?: string | null }>();
const mockSuppressedLines = new Set<number>();

// ---------------------------------------------------------------------------
// Wave-176: Real file diffing support for mock text_compare.
//
// When `text_compare` is given real readable paths, it reads their contents
// (via Playwright binding __MOCK_READ_FILE__, window.__MOCK_FILES__,
// localStorage file store, Node fs in node env, or fetch), splits lines
// per Rust engine semantics (strip \r, trailing \n does not create phantom
// empty line), runs difflib SequenceMatcher to produce identical row & hunk
// counts as python difflib ground truth, and serves those rows via
// `text_get_rows`, `text_find`, and `text_apply_edit`.
//
// When paths are fake or missing (or demo fixtures), it falls back 100% to
// `dumped.textRows` preserving existing fixture behavior for all existing tests.
// ---------------------------------------------------------------------------

interface MockFileReadResult {
  readonly content: string;
  readonly bytes?: number;
  readonly mtimeUnix?: number;
}

interface MockTextSession {
  readonly session: string;
  readonly rows: readonly DumpedTextRow[];
  readonly leftLines: number;
  readonly rightLines: number;
  readonly opCount: number;
  readonly leftPath: string;
  readonly rightPath: string;
  readonly leftMeta?: { readonly bytes?: number; readonly mtimeUnix?: number };
  readonly rightMeta?: { readonly bytes?: number; readonly mtimeUnix?: number };
}

const mockTextSessions = new Map<string, MockTextSession>();
let activeMockTextSessionId = "mock-text-1";

// Wave-176b: the fixture session mirrors the real backend contract —
// `text_get_rows` only serves sessions created by a prior `text_compare`.
// Unknown ids reject so `tryReuseSession` falls through to a real compare
// with the caller's (possibly new) paths instead of pinning stale fixture
// rows. The fixture entry is (re)registered on every fixture compare and
// lazily seeded for direct `mock-text-1` row reads (demo boot path).
function registerFixtureTextSession(
  rows: readonly DumpedTextRow[],
  leftPath: string,
  rightPath: string,
): MockTextSession {
  let leftLines = 0;
  let rightLines = 0;
  let opCount = 0;
  let prevKind = "";
  for (const row of rows) {
    if (row.left !== null) leftLines += 1;
    if (row.right !== null) rightLines += 1;
    if (row.kind !== prevKind) {
      opCount += 1;
      prevKind = row.kind;
    }
  }
  const sess: MockTextSession = {
    session: "mock-text-1",
    rows,
    leftLines,
    rightLines,
    opCount,
    leftPath,
    rightPath,
  };
  mockTextSessions.set("mock-text-1", sess);
  return sess;
}

function splitMockLines(text: string): string[] {
  if (text.length === 0) return [];
  const lines = text.split("\n").map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
  if (text.endsWith("\n")) lines.pop();
  return lines;
}

function mockSequenceMatcher(
  a: readonly string[],
  b: readonly string[],
): Array<[string, number, number, number, number]> {
  const b2j = new Map<string, number[]>();
  for (let j = 0; j < b.length; j += 1) {
    const elt = b[j];
    let list = b2j.get(elt);
    if (list === undefined) {
      list = [];
      b2j.set(elt, list);
    }
    list.push(j);
  }

  function findLongestMatch(alo: number, ahi: number, blo: number, bhi: number): [number, number, number] {
    let besti = alo;
    let bestj = blo;
    let bestsize = 0;
    let j2len = new Map<number, number>();
    for (let i = alo; i < ahi; i += 1) {
      const newj2len = new Map<number, number>();
      const list = b2j.get(a[i]);
      if (list !== undefined) {
        for (const j of list) {
          if (j < blo) continue;
          if (j >= bhi) break;
          const k = (j2len.get(j - 1) ?? 0) + 1;
          newj2len.set(j, k);
          if (k > bestsize) {
            besti = i - k + 1;
            bestj = j - k + 1;
            bestsize = k;
          }
        }
      }
      j2len = newj2len;
    }
    while (besti > alo && bestj > blo && a[besti - 1] === b[bestj - 1]) {
      besti -= 1;
      bestj -= 1;
      bestsize += 1;
    }
    while (besti + bestsize < ahi && bestj + bestsize < bhi && a[besti + bestsize] === b[bestj + bestsize]) {
      bestsize += 1;
    }
    return [besti, bestj, bestsize];
  }

  const queue: Array<[number, number, number, number]> = [[0, a.length, 0, b.length]];
  const matchingBlocks: Array<[number, number, number]> = [];
  while (queue.length > 0) {
    const [alo, ahi, blo, bhi] = queue.pop()!;
    const [i, j, k] = findLongestMatch(alo, ahi, blo, bhi);
    if (k > 0) {
      matchingBlocks.push([i, j, k]);
      if (alo < i && blo < j) queue.push([alo, i, blo, j]);
      if (i + k < ahi && j + k < bhi) queue.push([i + k, ahi, j + k, bhi]);
    }
  }
  matchingBlocks.sort((x, y) => (x[0] !== y[0] ? x[0] - y[0] : x[1] - y[1]));

  let i1 = 0;
  let j1 = 0;
  let k1 = 0;
  const nonAdjacent: Array<[number, number, number]> = [];
  for (const [i2, j2, k2] of matchingBlocks) {
    if (i1 + k1 === i2 && j1 + k1 === j2) {
      k1 += k2;
    } else {
      if (k1 > 0) nonAdjacent.push([i1, j1, k1]);
      i1 = i2;
      j1 = j2;
      k1 = k2;
    }
  }
  if (k1 > 0) nonAdjacent.push([i1, j1, k1]);
  nonAdjacent.push([a.length, b.length, 0]);

  const opcodes: Array<[string, number, number, number, number]> = [];
  let i = 0;
  let j = 0;
  for (const [ai, bj, size] of nonAdjacent) {
    let tag = "";
    if (i < ai && j < bj) tag = "replace";
    else if (i < ai) tag = "delete";
    else if (j < bj) tag = "insert";
    if (tag) opcodes.push([tag, i, ai, j, bj]);
    i = ai + size;
    j = bj + size;
    if (size > 0) opcodes.push(["equal", ai, i, bj, j]);
  }
  return opcodes;
}

function computeMockInlineSpans(
  left: string,
  right: string,
): Array<{ aStart: number; aEnd: number; bStart: number; bEnd: number }> {
  const ops = mockSequenceMatcher(left.split(""), right.split(""));
  const spans: Array<{ aStart: number; aEnd: number; bStart: number; bEnd: number }> = [];
  for (const [tag, i1, i2, j1, j2] of ops) {
    if (tag !== "equal") {
      spans.push({ aStart: i1, aEnd: i2, bStart: j1, bEnd: j2 });
    }
  }
  return spans;
}

function buildMockDiffRows(
  leftLines: readonly string[],
  rightLines: readonly string[],
  opts?: {
    ignoreWhitespace?: boolean;
    ignoreCase?: boolean;
    eol?: string;
    alignmentMode?: string;
    neverAlignDifferences?: boolean;
  },
): { rows: DumpedTextRow[]; opCount: number } {
  const normalize = (line: string): string => {
    let s = line;
    if (opts?.eol) s = s.replace(/\r/g, "");
    if (opts?.ignoreWhitespace) s = s.trim().split(/\s+/).join(" ");
    if (opts?.ignoreCase) s = s.toLowerCase();
    return s;
  };
  const keysA = leftLines.map(normalize);
  const keysB = rightLines.map(normalize);

  if (opts?.alignmentMode === "unaligned") {
    const rows: DumpedTextRow[] = [];
    const maxLen = Math.max(leftLines.length, rightLines.length);
    for (let i = 0; i < maxLen; i += 1) {
      const l = i < leftLines.length ? leftLines[i] : null;
      const r = i < rightLines.length ? rightLines[i] : null;
      if (l !== null && r !== null) {
        const equal = keysA[i] === keysB[i];
        rows.push({
          index: rows.length,
          kind: equal ? "equal" : "changed",
          left: l,
          right: r,
          inline: equal ? [] : computeMockInlineSpans(l, r),
        });
      } else if (l !== null) {
        rows.push({ index: rows.length, kind: "leftOnly", left: l, right: null, inline: [] });
      } else if (r !== null) {
        rows.push({ index: rows.length, kind: "rightOnly", left: null, right: r, inline: [] });
      }
    }
    return { rows, opCount: rows.length };
  }

  const opcodes = mockSequenceMatcher(keysA, keysB);

  const rows: DumpedTextRow[] = [];
  for (const [tag, i1, i2, j1, j2] of opcodes) {
    const len1 = i2 - i1;
    const len2 = j2 - j1;
    if (tag === "equal") {
      for (let k = 0; k < len1; k += 1) {
        const l = leftLines[i1 + k];
        const r = rightLines[j1 + k];
        const kind = l === r ? "equal" : "changed";
        const inline = l === r ? [] : computeMockInlineSpans(l, r);
        rows.push({ index: rows.length, kind, left: l, right: r, inline });
      }
    } else if (tag === "delete") {
      for (let k = 0; k < len1; k += 1) {
        rows.push({ index: rows.length, kind: "leftOnly", left: leftLines[i1 + k], right: null, inline: [] });
      }
    } else if (tag === "insert") {
      for (let k = 0; k < len2; k += 1) {
        rows.push({ index: rows.length, kind: "rightOnly", left: null, right: rightLines[j1 + k], inline: [] });
      }
    } else if (tag === "replace") {
      if (opts?.neverAlignDifferences) {
        for (let k = 0; k < len1; k += 1) {
          rows.push({ index: rows.length, kind: "leftOnly", left: leftLines[i1 + k], right: null, inline: [] });
        }
        for (let k = 0; k < len2; k += 1) {
          rows.push({ index: rows.length, kind: "rightOnly", left: null, right: rightLines[j1 + k], inline: [] });
        }
      } else {
        const paired = Math.min(len1, len2);
        for (let k = 0; k < paired; k += 1) {
          const l = leftLines[i1 + k];
          const r = rightLines[j1 + k];
          rows.push({ index: rows.length, kind: "changed", left: l, right: r, inline: computeMockInlineSpans(l, r) });
        }
        for (let k = paired; k < len1; k += 1) {
          rows.push({ index: rows.length, kind: "leftOnly", left: leftLines[i1 + k], right: null, inline: [] });
        }
        for (let k = paired; k < len2; k += 1) {
          rows.push({ index: rows.length, kind: "rightOnly", left: null, right: rightLines[j1 + k], inline: [] });
        }
      }
    }
  }
  return { rows, opCount: opcodes.length };
}

async function readMockFile(path: string): Promise<MockFileReadResult | null> {
  if (!path || typeof path !== "string" || path.trim() === "") return null;
  // Always preserve fixture behavior for demo fixture candidate paths
  if (path.includes("fixtures/t_left.txt") || path.includes("fixtures/t_right.txt")) {
    return null;
  }

  // 1. Playwright exposed function or window mock hooks
  if (typeof window !== "undefined") {
    const w = window as unknown as Record<string, unknown>;
    const readerFn = w["__MOCK_READ_FILE__"] ?? w["__MOCK_FILE_READER__"];
    if (typeof readerFn === "function") {
      try {
        const res = await (readerFn as (p: string) => Promise<unknown> | unknown)(path);
        if (typeof res === "string") {
          return { content: res, bytes: res.length, mtimeUnix: Math.floor(Date.now() / 1000) };
        }
        if (res && typeof res === "object") {
          const r = res as Record<string, unknown>;
          if (typeof r["content"] === "string") {
            return {
              content: r["content"] as string,
              bytes: typeof r["bytes"] === "number" ? (r["bytes"] as number) : (r["content"] as string).length,
              mtimeUnix: typeof r["mtimeUnix"] === "number" ? (r["mtimeUnix"] as number) : Math.floor(Date.now() / 1000),
            };
          }
        }
      } catch {}
    }

    if (w["__MOCK_FILES__"] && typeof w["__MOCK_FILES__"] === "object") {
      const dict = w["__MOCK_FILES__"] as Record<string, unknown>;
      const val = dict[path];
      if (typeof val === "string") {
        return { content: val, bytes: val.length, mtimeUnix: Math.floor(Date.now() / 1000) };
      }
      if (val && typeof val === "object" && typeof (val as Record<string, unknown>)["content"] === "string") {
        const v = val as Record<string, unknown>;
        return {
          content: v["content"] as string,
          bytes: typeof v["bytes"] === "number" ? (v["bytes"] as number) : (v["content"] as string).length,
          mtimeUnix: typeof v["mtimeUnix"] === "number" ? (v["mtimeUnix"] as number) : Math.floor(Date.now() / 1000),
        };
      }
    }

    try {
      if (window.localStorage) {
        const raw = window.localStorage.getItem("autocompare:mockFileStore:v1");
        if (raw) {
          const dict = JSON.parse(raw) as Record<string, unknown>;
          const val = dict[path];
          if (typeof val === "string") {
            return { content: val, bytes: val.length, mtimeUnix: Math.floor(Date.now() / 1000) };
          }
        }
      }
    } catch {}
  }

  // 2. Node.js environment (e.g. testing in Node or test harness)
  try {
    if (typeof process !== "undefined" && process.versions?.node) {
      const fsSpec = ["node", "fs"].join(":");
      const fsMod = await import(/* @vite-ignore */ fsSpec);
      if (fsMod && fsMod.existsSync && fsMod.existsSync(path)) {
        const stat = fsMod.statSync(path);
        const content = fsMod.readFileSync(path, "utf8");
        return { content, bytes: stat.size, mtimeUnix: Math.floor(stat.mtimeMs / 1000) };
      }
    }
  } catch {}

  // NOTE (Wave-176b): no `fetch("/@fs/...")` fallback here. Under vite dev
  // the SPA fallback serves index.html (or another substitute document)
  // for missing files, so fake paths would read as identical content
  // instead of falling back to the dumped fixture. Unreadable => null.
  return null;
}

interface MockFormatPluginEntry {
  readonly id: string;
  readonly name: string;
  readonly extensions: readonly string[];
  readonly kind: "canonical_json" | "normalize_eol" | "external" | "custom";
  readonly grammarPreset?: string;
  readonly readOnly: boolean;
  readonly priority: number;
  readonly sortKeys?: boolean;
  readonly stripTrailingWhitespace?: boolean;
}

const DEFAULT_MOCK_FORMAT_CONVERTER: MockFormatPluginEntry = {
  id: "canonical-json",
  name: "Canonical JSON",
  extensions: ["json"],
  kind: "canonical_json",
  grammarPreset: "json",
  readOnly: false,
  priority: 20,
  sortKeys: true,
};

let mockFormatConverters: MockFormatPluginEntry[] = [DEFAULT_MOCK_FORMAT_CONVERTER];
let mockFormatsTomlText = "";

export function __mockSetExternalFormatsTomlForTests(toml: string | null): void {
  mockFormatsTomlText = toml ?? "";
}

function slugifyMockRuleId(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return slug || "custom-format";
}

function extractMockLogicalExtension(filePath: string): string | null {
  const trimmed = filePath.trim();
  const hashIdx = trimmed.indexOf("#");
  const logical =
    hashIdx >= 0 && trimmed.slice(hashIdx + 1).trim().replace(/^\/+/, "").length > 0
      ? trimmed.slice(hashIdx + 1).trim().replace(/^\/+/, "")
      : trimmed;
  const fileName = logical.split(/[\\/]/).pop() ?? "";
  const dot = fileName.lastIndexOf(".");
  if (dot <= 0) return null;
  return fileName.slice(dot + 1).toLowerCase();
}

function findMockFormatConverter(filePath: string): MockFormatPluginEntry | null {
  const ext = extractMockLogicalExtension(filePath);
  if (!ext) return null;
  let best: MockFormatPluginEntry | null = null;
  for (const conv of mockFormatConverters) {
    if (conv.extensions.includes(ext)) {
      if (best === null || conv.priority > best.priority) {
        best = conv;
      }
    }
  }
  return best;
}

function applyMockFormatConverter(conv: MockFormatPluginEntry, raw: string): string {
  if (conv.kind === "canonical_json") {
    const sortDeep = (val: unknown): unknown => {
      if (Array.isArray(val)) return val.map(sortDeep);
      if (val && typeof val === "object") {
        const sorted: Record<string, unknown> = {};
        const keys = conv.sortKeys === false
          ? Object.keys(val as Record<string, unknown>)
          : Object.keys(val as Record<string, unknown>).sort();
        for (const k of keys) {
          sorted[k] = sortDeep((val as Record<string, unknown>)[k]);
        }
        return sorted;
      }
      return val;
    };
    const parsed = JSON.parse(raw) as unknown;
    return `${JSON.stringify(sortDeep(parsed), null, 2)}\n`;
  }
  if (conv.kind === "normalize_eol") {
    const norm = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    if (!conv.stripTrailingWhitespace) return norm;
    const trailingNewline = norm.endsWith("\n");
    const trimmed = norm
      .split("\n")
      .map((l) => l.replace(/[ \t]+$/, ""))
      .join("\n");
    return trailingNewline && !trimmed.endsWith("\n") ? `${trimmed}\n` : trimmed;
  }
  return raw;
}

function parseMockFormatsToml(tomlText: string): MockFormatPluginEntry[] {
  const blocks: Array<Record<string, string>> = [];
  let current: Record<string, string> | null = null;
  const stripComment = (line: string): string => {
    let inQuotes = false;
    for (let i = 0; i < line.length; i += 1) {
      const ch = line[i];
      if (ch === '"') inQuotes = !inQuotes;
      else if (ch === "#" && !inQuotes) return line.slice(0, i);
    }
    return line;
  };
  const unquote = (raw: string): string => {
    const s = raw.trim();
    if (s.length >= 2 && s.startsWith('"') && s.endsWith('"')) return s.slice(1, -1);
    throw new Error(`invalid format converter config: expected quoted string, got '${s}'`);
  };
  const parseArr = (raw: string): string[] => {
    const s = raw.trim();
    if (!s.startsWith("[") || !s.endsWith("]")) {
      throw new Error(`invalid format converter config: expected string array [...], got '${s}'`);
    }
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    return inner
      .split(",")
      .map((p) => p.trim())
      .filter(Boolean)
      .map(unquote);
  };
  const parseBool = (raw: string): boolean => {
    const s = raw.trim();
    if (s === "true") return true;
    if (s === "false") return false;
    throw new Error(`invalid format converter config: expected boolean true/false, got '${s}'`);
  };

  const lines = tomlText.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = stripComment(lines[i] ?? "").trim();
    if (!line) continue;
    if (line === "[[format]]") {
      if (current !== null) blocks.push(current);
      current = {};
      continue;
    }
    const eqIdx = line.indexOf("=");
    if (eqIdx < 0) {
      throw new Error(`invalid format converter config: line ${i + 1}: expected 'key = value'`);
    }
    const key = line.slice(0, eqIdx).trim();
    const val = line.slice(eqIdx + 1).trim();
    if (current === null) {
      throw new Error(
        `invalid format converter config: line ${i + 1}: key '${key}' appears before [[format]] header`,
      );
    }
    current[key] = val;
  }
  if (current !== null) blocks.push(current);

  const parsedRules = blocks.map((kv) => {
    if (kv["name"] === undefined) throw new Error("invalid format converter config: missing 'name'");
    if (kv["extensions"] === undefined) {
      throw new Error("invalid format converter config: missing 'extensions'");
    }
    if (kv["kind"] === undefined) throw new Error("invalid format converter config: missing 'kind'");
    const name = unquote(kv["name"]);
    const extensions = parseArr(kv["extensions"]).map((e) => e.replace(/^\.+/, "").toLowerCase());
    const kindRaw = unquote(kv["kind"]);
    if (kindRaw !== "canonical_json" && kindRaw !== "normalize_eol" && kindRaw !== "external") {
      throw new Error(`invalid format converter config: unsupported converter kind '${kindRaw}'`);
    }
    if (kindRaw === "external") {
      if (kv["program"] === undefined || !unquote(kv["program"]).trim()) {
        throw new Error("invalid format converter config: external converter requires 'program'");
      }
    }
    const grammarPreset =
      kv["grammar"] !== undefined ? unquote(kv["grammar"]).trim().toLowerCase() || undefined : undefined;
    const readOnly = kv["read_only"] !== undefined ? parseBool(kv["read_only"]) : false;
    const sortKeys = kv["sort_keys"] !== undefined ? parseBool(kv["sort_keys"]) : true;
    const stripTrailingWhitespace =
      kv["strip_trailing_whitespace"] !== undefined ? parseBool(kv["strip_trailing_whitespace"]) : false;
    return {
      name,
      extensions,
      kind: kindRaw as "canonical_json" | "normalize_eol" | "external",
      ...(grammarPreset ? { grammarPreset } : {}),
      readOnly,
      sortKeys,
      stripTrailingWhitespace,
    };
  });

  const total = parsedRules.length;
  return parsedRules.map((rule, idx) => ({
    id: `cfg1-${slugifyMockRuleId(rule.name)}-${idx + 1}`,
    name: rule.name,
    extensions: rule.extensions,
    kind: rule.kind,
    ...(rule.grammarPreset ? { grammarPreset: rule.grammarPreset } : {}),
    readOnly: rule.readOnly,
    priority: 100 + (total - idx),
    sortKeys: rule.sortKeys,
    stripTrailingWhitespace: rule.stripTrailingWhitespace,
  }));
}

export function __mockTextEditResetForTests(): void {
  mockTextEdits.clear();
  mockSuppressedLines.clear();
  mockTextSessions.clear();
  activeMockTextSessionId = "mock-text-1";
  mockFormatConverters = [DEFAULT_MOCK_FORMAT_CONVERTER];
  mockFormatsTomlText = "";
}

const mockScopedKv = new Map<string, Map<string, string>>();

function normalizeMockScope(raw: string): "ui_prefs" | "ephemeral" {
  const s = raw.trim();
  if (s === "ui_prefs" || s === "prefs" || s === "local") return "ui_prefs";
  if (s === "ephemeral" || s === "session") return "ephemeral";
  throw new Error(`unsupported kv scope '${raw}'; expected 'ui_prefs' or 'ephemeral'`);
}

function getMockScopeMap(scope: "ui_prefs" | "ephemeral"): Map<string, string> {
  let map = mockScopedKv.get(scope);
  if (!map) {
    map = new Map<string, string>();
    mockScopedKv.set(scope, map);
  }
  return map;
}

const MOCK_BUILTIN_COMPARATORS = [
  {
    id: "text",
    title: "Text Compare",
    subtitle: "Line-by-line text comparison with case and whitespace rules",
    extensions: [] as string[],
    priority: 10,
    capabilities: ["two_way", "paged_rows", "inline_edit"],
  },
  {
    id: "folder",
    title: "Folder Compare",
    subtitle: "Recursive directory hierarchy comparison",
    extensions: [] as string[],
    priority: 10,
    capabilities: ["two_way", "directory_tree"],
  },
  {
    id: "table",
    title: "Table Compare",
    subtitle: "Cell-by-cell CSV and TSV tabular comparison",
    extensions: [".csv", ".tsv"],
    priority: 20,
    capabilities: ["two_way", "paged_rows", "inline_edit"],
  },
  {
    id: "hex",
    title: "Hex Compare",
    subtitle: "Byte-by-byte binary file inspection and diffing",
    extensions: [".bin", ".exe", ".dll", ".so", ".dylib", ".wasm", ".o"],
    priority: 15,
    capabilities: ["two_way", "paged_rows", "inline_edit"],
  },
  {
    id: "picture",
    title: "Picture Compare",
    subtitle: "Pixel-by-pixel PNG, BMP, and PPM comparison",
    extensions: [".png", ".bmp", ".ppm"],
    priority: 30,
    capabilities: ["two_way", "read_only"],
  },
  {
    id: "audio",
    title: "Audio Compare",
    subtitle: "Sample-level WAV and MP3 waveform comparison",
    extensions: [".wav", ".mp3"],
    priority: 30,
    capabilities: ["two_way", "read_only"],
  },
] as const;

function inferMockComparatorId(rawPath: string): string {
  const first = rawPath.trim().toLowerCase();
  if (!first) return "text";
  let bestId: string | null = null;
  let bestPrio = -Infinity;
  for (const desc of MOCK_BUILTIN_COMPARATORS) {
    if (desc.extensions.length === 0) continue;
    if (desc.extensions.some((ext) => first.endsWith(ext)) && desc.priority > bestPrio) {
      bestId = desc.id;
      bestPrio = desc.priority;
    }
  }
  if (bestId !== null) return bestId;
  const base = first.split(/[\\/]/).pop() ?? "";
  if (first.endsWith("/") || first.endsWith("\\") || (base !== "" && !base.includes("."))) {
    return "folder";
  }
  return "text";
}

export async function mockInvoke<T>(cmd: string, _args?: Record<string, unknown>): Promise<T> {
  const args: Record<string, unknown> = _args ?? {};

  if (cmd === "vfs_schemes") {
    return ["bcss", "file", "tar", "tgz", "zip"] as unknown as T;
  }

  if (cmd === "vfs_providers") {
    return [
      { id: "bcss", title: "Session Snapshot (.bcss)", schemes: ["bcss"], extensions: ["bcss"], readOnly: true, priority: 25 },
      { id: "local", title: "Local Filesystem", schemes: ["file"], extensions: [], readOnly: false, priority: -100 },
      { id: "tar_gz", title: "Tar / Gzip Archive", schemes: ["tar", "tgz"], extensions: ["tar.gz", "tgz", "tar", "gz"], readOnly: true, priority: 20 },
      { id: "zip", title: "Zip Archive", schemes: ["zip"], extensions: ["zip"], readOnly: true, priority: 20 },
    ] as unknown as T;
  }

  if (cmd === "format_list") {
    return mockFormatConverters.map((c) => ({
      id: c.id,
      name: c.name,
      extensions: [...c.extensions],
      kind: c.kind,
      ...(c.grammarPreset ? { grammarPreset: c.grammarPreset } : {}),
      readOnly: c.readOnly,
      priority: c.priority,
    })) as unknown as T;
  }

  if (cmd === "format_convert") {
    const path = strArg(args, ["path"], "");
    const content = strArg(args, ["content"], "");
    const matched = findMockFormatConverter(path);
    if (matched) {
      return {
        converted: true,
        content: applyMockFormatConverter(matched, content),
      } as unknown as T;
    }
    return { converted: false, content } as unknown as T;
  }

  if (cmd === "format_save_config") {
    const toml = strArg(args, ["toml", "tomlText", "toml_text", "content"], "");
    const overlay = parseMockFormatsToml(toml);
    mockFormatsTomlText = toml;
    mockFormatConverters = [DEFAULT_MOCK_FORMAT_CONVERTER, ...overlay];
    const descriptors = mockFormatConverters.map((c) => ({
      id: c.id,
      name: c.name,
      extensions: [...c.extensions],
      kind: c.kind,
      ...(c.grammarPreset ? { grammarPreset: c.grammarPreset } : {}),
      readOnly: c.readOnly,
      priority: c.priority,
    }));
    return {
      configPath: "/mock-app-config/autocompare/autocompare.formats.toml",
      rulesSaved: overlay.length,
      formats: descriptors,
      warnings: [],
    } as unknown as T;
  }

  if (cmd === "format_load_config") {
    if (typeof window !== "undefined") {
      const w = window as unknown as Record<string, unknown>;
      if (typeof w["__MOCK_EXTERNAL_FORMATS_TOML__"] === "string") {
        mockFormatsTomlText = w["__MOCK_EXTERNAL_FORMATS_TOML__"] as string;
      }
    }
    const warnings: string[] = [];
    const hasToml = mockFormatsTomlText.trim().length > 0;
    if (hasToml) {
      try {
        const overlay = parseMockFormatsToml(mockFormatsTomlText);
        mockFormatConverters = [DEFAULT_MOCK_FORMAT_CONVERTER, ...overlay];
      } catch (err) {
        warnings.push(err instanceof Error ? err.message : String(err));
      }
    }
    const descriptors = mockFormatConverters.map((c) => ({
      id: c.id,
      name: c.name,
      extensions: [...c.extensions],
      kind: c.kind,
      ...(c.grammarPreset ? { grammarPreset: c.grammarPreset } : {}),
      readOnly: c.readOnly,
      priority: c.priority,
    }));
    return {
      configPath: "/mock-app-config/autocompare/autocompare.formats.toml",
      ...(hasToml ? { sourcePath: "/mock-app-config/autocompare/autocompare.formats.toml" } : {}),
      exists: hasToml,
      toml: mockFormatsTomlText,
      formats: descriptors,
      warnings,
    } as unknown as T;
  }

  if (cmd === "grammar_list") {
    return listGrammarPresets() as unknown as T;
  }

  if (cmd === "grammar_resolve") {
    const presetName = strArg(args, ["presetName", "preset_name"], "").trim();
    const path = strArg(args, ["path"], "").trim();
    const resolved =
      (presetName && presetName.toLowerCase() !== "default"
        ? getGrammarPreset(presetName)
        : undefined) ??
      (path ? resolveGrammarForPath(path) : undefined) ??
      getGrammarPreset("default") ??
      null;
    return resolved as unknown as T;
  }

  if (cmd === "grammar_highlight_line") {
    const line = strArg(args, ["line"], "");
    const presetName = strArg(args, ["presetName", "preset_name"], "").trim();
    const path = strArg(args, ["path"], "").trim();
    const resolved =
      (presetName && presetName.toLowerCase() !== "default"
        ? getGrammarPreset(presetName)
        : undefined) ??
      (path ? resolveGrammarForPath(path) : undefined) ??
      getGrammarPreset("default");
    const uiLang = resolved?.uiHighlightLang ?? "plain";
    const tokens = tokenizeLine(line, uiLang, resolved);
    return tokens.map((tok) => ({
      start: tok.start,
      end: tok.end,
      kind: tok.type,
    })) as unknown as T;
  }

  if (cmd === "comparator_list") {
    return MOCK_BUILTIN_COMPARATORS.map((d) => ({
      ...d,
      extensions: [...d.extensions],
      capabilities: [...d.capabilities],
    })) as unknown as T;
  }

  if (cmd === "comparator_run") {
    const leftPath = strArg(args, ["leftPath", "left_path", "left"], "");
    const rightPath = strArg(args, ["rightPath", "right_path", "right"], "");
    const rawId = strArg(args, ["comparatorId", "comparator_id"], "").trim();
    const resolvedId = rawId
      ? MOCK_BUILTIN_COMPARATORS.find((d) => d.id.toLowerCase() === rawId.toLowerCase())?.id ??
        null
      : inferMockComparatorId(leftPath || rightPath);
    if (!resolvedId) {
      throw new Error(`unknown comparator plugin: '${rawId}'`);
    }
    const samePath = leftPath !== "" && leftPath === rightPath;
    return {
      comparatorId: resolvedId,
      verdict: samePath ? "identical" : "different",
      leftCount: 1,
      rightCount: 1,
      diffCount: samePath ? 0 : 1,
      details: {},
    } as unknown as T;
  }

  if (cmd === "store_get" || cmd === "store_put" || cmd === "store_del" || cmd === "store_list") {
    const scope = normalizeMockScope(strArg(args, ["scope"], ""));
    const map = getMockScopeMap(scope);
    const webStorage =
      typeof window !== "undefined"
        ? scope === "ephemeral"
          ? window.sessionStorage
          : window.localStorage
        : undefined;
    const prefix = `autocompare:store:${scope}:`;

    if (cmd === "store_get") {
      const key = strArg(args, ["key"], "");
      if (!key) throw new Error("key must not be empty");
      if (map.has(key)) return (map.get(key) ?? null) as unknown as T;
      try {
        const val = webStorage?.getItem(`${prefix}${key}`) ?? null;
        if (val !== null) map.set(key, val);
        return val as unknown as T;
      } catch {
        return null as unknown as T;
      }
    }
    if (cmd === "store_put") {
      const key = strArg(args, ["key"], "");
      const value = strArg(args, ["value"], "");
      if (!key) throw new Error("key must not be empty");
      map.set(key, value);
      try {
        webStorage?.setItem(`${prefix}${key}`, value);
      } catch {
        // Ignore browser quota errors
      }
      return null as unknown as T;
    }
    if (cmd === "store_del") {
      const key = strArg(args, ["key"], "");
      if (!key) throw new Error("key must not be empty");
      map.delete(key);
      try {
        webStorage?.removeItem(`${prefix}${key}`);
      } catch {
        // Ignore browser storage errors
      }
      return null as unknown as T;
    }
    const keys = new Set<string>(map.keys());
    try {
      if (webStorage) {
        for (let i = 0; i < webStorage.length; i += 1) {
          const k = webStorage.key(i);
          if (k && k.startsWith(prefix)) keys.add(k.slice(prefix.length));
        }
      }
    } catch {
      // Ignore browser storage errors
    }
    return Array.from(keys).sort() as unknown as T;
  }

  // Wave-65: localStorage-backed mock session store (mock branch ONLY).
  // The real backend persists under the system temp dir; the mock mirrors
  // that here so boot-restore across page.reload() is provable in WebKit.
  // Additive only: no existing mock case is touched, production never runs
  // this path.
  const store = mockSessionStoreRead();

  switch (cmd) {
    case "session_list": {
      return Object.entries(store).map(([id, doc]) => ({
        id,
        name: typeof doc.name === "string" && doc.name !== "" ? doc.name : id,
        tabs: Array.isArray(doc.tabs) ? doc.tabs.length : 0,
        locked: doc.locked === true,
      })) as unknown as T;
    }
    case "session_save": {
      const descriptor = args["descriptor"];
      if (typeof descriptor !== "object" || descriptor === null || Array.isArray(descriptor)) {
        return Promise.resolve([] as unknown as T);
      }
      const id = mockSessionStoreMint();
      store[id] = descriptor as SessionDocument;
      mockSessionStoreWrite(store);
      return id as unknown as T;
    }
    case "session_load": {
      const id = strArg(args, ["id"], "");
      const doc = store[id];
      if (!doc) throw new Error(`unknown session: ${id}`);
      return doc as unknown as T;
    }
    case "session_delete": {
      const id = strArg(args, ["id"], "");
      if (store[id] !== undefined) {
        delete store[id];
        mockSessionStoreWrite(store);
      }
      return true as unknown as T;
    }
    case "sync_menu_states": {
      return true as unknown as T;
    }
    case "settings_get": {
      return { ...mockAppSettings } as unknown as T;
    }
    case "settings_set": {
      const patch = args["patch"];
      if (patch && typeof patch === "object" && !Array.isArray(patch)) {
        const p = patch as Record<string, unknown>;
        mockAppSettings = {
          ...mockAppSettings,
          ...(typeof p["theme"] === "string" ? { theme: p["theme"] } : {}),
          ...(typeof p["keymap"] === "string" ? { keymap: p["keymap"] } : {}),
          ...(typeof p["grammar_preset_name"] === "string"
            ? { grammar_preset_name: p["grammar_preset_name"] }
            : {}),
          ...(Array.isArray(p["grammar_presets"])
            ? {
                grammar_presets: p["grammar_presets"] as AppSettings["grammar_presets"],
              }
            : {}),
          ...(typeof p["font_family"] === "string" || p["font_family"] === null
            ? { font_family: p["font_family"] as string | null }
            : {}),
          ...(typeof p["font_size"] === "number" || p["font_size"] === null
            ? { font_size: p["font_size"] as number | null }
            : {}),
          ...(typeof p["tab_size"] === "number" || p["tab_size"] === null
            ? { tab_size: p["tab_size"] as number | null }
            : {}),
          ...(typeof p["auto_save"] === "boolean" ? { auto_save: p["auto_save"] } : {}),
          ...(typeof p["show_line_numbers"] === "boolean"
            ? { show_line_numbers: p["show_line_numbers"] }
            : {}),
          ...(typeof p["locked"] === "boolean" ? { locked: p["locked"] } : {}),
        };
      }
      hydrateClientGrammarFromSettings(mockAppSettings);
      return { ...mockAppSettings } as unknown as T;
    }
    case "report_export": {
      const outPath = strArg(args, ["out_path", "outPath"], "autocompare-report.html");
      return (outPath.startsWith("/") ? outPath : `/tmp/${outPath}`) as unknown as T;
    }
  }

  const dumped = await loadDumped();
  if (dumped === null) {
    // Fixture file missing: preserve the pre-4A empty-fixture behavior so
    // every view degrades to its "empty" state instead of crashing.
    return Promise.resolve([] as unknown as T);
  }
  switch (cmd) {
    case "text_compare": {
      const leftPath = strArg(args, ["left"], "");
      const rightPath = strArg(args, ["right"], "");
      const [leftRes, rightRes] = await Promise.all([
        readMockFile(leftPath),
        readMockFile(rightPath),
      ]);

      const rawOpts = (args["opts"] && typeof args["opts"] === "object" ? args["opts"] : undefined) as
        | Record<string, unknown>
        | undefined;

      const ws =
        args["ignore_whitespace"] === true ||
        args["ignoreWhitespace"] === true ||
        rawOpts?.["ignore_whitespace"] === true ||
        rawOpts?.["ignoreWhitespace"] === true;
      const cs =
        args["ignore_case"] === true ||
        args["ignoreCase"] === true ||
        rawOpts?.["ignore_case"] === true ||
        rawOpts?.["ignoreCase"] === true;
      const minor =
        args["minor_unimportant"] === true ||
        args["minorUnimportant"] === true ||
        rawOpts?.["minor_unimportant"] === true ||
        rawOpts?.["minorUnimportant"] === true;
      const convertFmt =
        args["convert_format"] === true ||
        args["convertFormat"] === true ||
        rawOpts?.["convert_format"] === true ||
        rawOpts?.["convertFormat"] === true;
      const enc =
        typeof args["encoding"] === "string" && args["encoding"] !== ""
          ? (args["encoding"] as string)
          : typeof rawOpts?.["encoding"] === "string" && rawOpts["encoding"] !== ""
            ? (rawOpts["encoding"] as string)
            : undefined;
      const eol =
        typeof args["eol"] === "string" && args["eol"] !== ""
          ? (args["eol"] as string)
          : typeof rawOpts?.["eol"] === "string" && rawOpts["eol"] !== ""
            ? (rawOpts["eol"] as string)
            : undefined;
      const suppRaw =
        args["suppressedLines"] ??
        args["suppressed_lines"] ??
        rawOpts?.["suppressedLines"] ??
        rawOpts?.["suppressed_lines"];
      const supp = Array.isArray(suppRaw) ? (suppRaw as number[]) : undefined;

      const hasIgnoreFlags =
        typeof args["ignore_whitespace"] === "boolean" ||
        typeof args["ignore_case"] === "boolean" ||
        typeof args["ignoreWhitespace"] === "boolean" ||
        typeof args["ignoreCase"] === "boolean" ||
        typeof args["minor_unimportant"] === "boolean" ||
        typeof args["minorUnimportant"] === "boolean" ||
        typeof args["convert_format"] === "boolean" ||
        typeof args["convertFormat"] === "boolean" ||
        (typeof args["encoding"] === "string" && args["encoding"] !== "") ||
        (typeof args["eol"] === "string" && args["eol"] !== "") ||
        Array.isArray(args["suppressed_lines"]) ||
        Array.isArray(args["suppressedLines"]) ||
        (rawOpts !== undefined &&
          (ws || cs || minor || convertFmt || enc !== undefined || eol !== undefined || (supp !== undefined && supp.length > 0)));

      mockSuppressedLines.clear();
      if (supp !== undefined) {
        for (const idx of supp) mockSuppressedLines.add(idx);
      }

      const maybeConvertMockContent = (filePath: string, raw: string): string => {
        if (!convertFmt) return raw;
        const matched = findMockFormatConverter(filePath);
        return matched ? applyMockFormatConverter(matched, raw) : raw;
      };

      let rows: readonly DumpedTextRow[];
      let leftLines = 0;
      let rightLines = 0;
      let opCount = 0;
      let sessionId = "mock-text-1";
      let leftMeta: { readonly bytes?: number; readonly mtimeUnix?: number } | undefined;
      let rightMeta: { readonly bytes?: number; readonly mtimeUnix?: number } | undefined;

      if (leftRes !== null && rightRes !== null) {
        const lContent = maybeConvertMockContent(leftPath, leftRes.content);
        const rContent = maybeConvertMockContent(rightPath, rightRes.content);
        const lLines = splitMockLines(lContent);
        const rLines = splitMockLines(rContent);
        leftLines = lLines.length;
        rightLines = rLines.length;
        leftMeta = { bytes: leftRes.bytes, mtimeUnix: leftRes.mtimeUnix };
        rightMeta = { bytes: rightRes.bytes, mtimeUnix: rightRes.mtimeUnix };

        const alignMode = strArg(args, ["alignmentMode", "alignment_mode"], "standard");
        const neverAlign =
          args["neverAlignDifferences"] === true || args["never_align_differences"] === true;
        const diffResult = buildMockDiffRows(lLines, rLines, {
          ignoreWhitespace: ws,
          ignoreCase: cs,
          eol,
          alignmentMode: alignMode,
          neverAlignDifferences: neverAlign,
        });
        rows = diffResult.rows;
        opCount = diffResult.opCount;
        sessionId = `mock-text-real-${Date.now()}`;
        mockTextSessions.set(sessionId, {
          session: sessionId,
          rows,
          leftLines,
          rightLines,
          opCount,
          leftPath,
          rightPath,
          leftMeta,
          rightMeta,
        });
        activeMockTextSessionId = sessionId;
      } else {
        const fixture = registerFixtureTextSession(dumped.textRows, leftPath, rightPath);
        rows = fixture.rows;
        leftLines = fixture.leftLines;
        rightLines = fixture.rightLines;
        opCount = fixture.opCount;
        activeMockTextSessionId = "mock-text-1";
      }

      const base = {
        session: sessionId,
        leftPath,
        rightPath,
        leftLines,
        rightLines,
        rows: rows.length,
        opCount,
        exact: true,
        truncated: false,
      } as unknown as Record<string, unknown>;

      base["leftMeta"] = leftMeta ?? { bytes: 24320, mtimeUnix: 1795800000 };
      base["rightMeta"] = rightMeta ?? { bytes: 24480, mtimeUnix: 1795803600 };

      if (hasIgnoreFlags) {
        const matchedConv = convertFmt
          ? findMockFormatConverter(leftPath) ?? findMockFormatConverter(rightPath)
          : null;
        const applied: Record<string, unknown> = {
          ignoreWhitespace: ws,
          ignoreCase: cs,
          minorUnimportant: minor,
          convertFormat: convertFmt,
        };
        if (matchedConv) applied.convertedFormatId = matchedConv.id;
        if (enc !== undefined) applied.encoding = enc;
        if (eol !== undefined) applied.eol = eol;
        if (supp !== undefined) applied.suppressedLines = supp;

        base["appliedOptions"] = applied;
        base["ignoreWhitespace"] = ws;
        base["ignoreCase"] = cs;
        base["minorUnimportant"] = minor;
        if (enc !== undefined) base["encoding"] = enc;
        if (eol !== undefined) base["eol"] = eol;
        if (supp !== undefined) base["suppressedLines"] = supp;
      }
      return base as unknown as T;
    }
    case "text_get_rows": {
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const sess =
        mockTextSessions.get(sessId) ??
        (sessId === "mock-text-1"
          ? registerFixtureTextSession(dumped.textRows, "", "")
          : undefined);
      if (sess === undefined) {
        // Real-backend parity: unknown/stale ids reject so the view runs
        // a fresh `text_compare` instead of rendering stale rows.
        throw new Error(`unknown text session '${sessId}'`);
      }
      const sourceRows = sess.rows;
      const total = sourceRows.length;
      const start = Math.min(numArg(args, ["start"], 0), total);
      const limit = Math.min(numArg(args, ["limit"], 200), 500);
      const rows = sourceRows.slice(start, start + limit).map((row) => {
        const patch = mockTextEdits.get(row.index);
        const left = patch !== undefined && patch.left !== undefined ? patch.left : row.left;
        const right = patch !== undefined && patch.right !== undefined ? patch.right : row.right;
        // Mock-only kind recompute: a patched row whose sides are both
        // present and identical becomes equal (spans cleared); orphans
        // keep their kind (null edits are rejected below anyway).
        const kind =
          left !== null && right !== null && left === right
            ? "equal"
            : row.kind;
        const suppressed = mockSuppressedLines.has(row.index);
        return {
          ...row,
          left,
          right,
          kind,
          inline: left !== null && right !== null && left === right ? [] : (row.inline ?? []),
          suppressed,
        };
      });
      return { session: sessId, start, total, rows } as unknown as T;
    }
    case "text_find": {
      // Wave-127: full-fixture search mirroring backend `text_find`
      // (`find_in_rows` in `commands/text.rs`): case-sensitive
      // substring over ALL cached rows, first hit wins (`down` scans
      // top-first left-then-right, `up` scans bottom-first
      // right-then-left). Lets the TextView prove its beyond-loaded-
      // rows fallback under `VITE_MOCK_IPC=1`. Empty query resolves
      // null (the view never sends one; the real backend errors).
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const sess = mockTextSessions.get(sessId);
      const sourceRows = sess !== undefined ? sess.rows : dumped.textRows;
      const query = strArg(args, ["query"], "");
      const direction = strArg(args, ["direction"], "down");
      if (query === "") return null as unknown as T;
      const ordered =
        direction === "up" ? [...sourceRows].reverse() : sourceRows;
      for (const row of ordered) {
        const sides: ReadonlyArray<{ readonly side: string; readonly line: string | null }> =
          direction === "up"
            ? [
                { side: "right", line: row.right },
                { side: "left", line: row.left },
              ]
            : [
                { side: "left", line: row.left },
                { side: "right", line: row.right },
              ];
        for (const { side, line } of sides) {
          if (line !== null && line.includes(query)) {
            return { index: row.index, side, column: line.indexOf(query), line } as unknown as T;
          }
        }
      }
      return null as unknown as T;
    }
    case "text_apply_edit": {
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const sess = mockTextSessions.get(sessId);
      const sourceRows = sess !== undefined ? sess.rows : dumped.textRows;
      const index = numArg(args, ["index"], -1);
      const side = strArg(args, ["side"], "");
      const text = strArg(args, ["text"], "");
      if (!Number.isInteger(index) || index < 0 || index >= sourceRows.length) {
        throw new Error(`row index ${index} out of range`);
      }
      if (side !== "left" && side !== "right") {
        throw new Error(`unknown side '${side}'`);
      }
      const row = sourceRows[index];
      if (row === undefined || row.index !== index) {
        throw new Error(`row index ${index} out of range`);
      }
      const cell = side === "left" ? row.left : row.right;
      if (cell === null || cell === undefined) {
        throw new Error(`row ${index} has no ${side} content to edit`);
      }
      if (typeof args["text"] !== "string") {
        throw new Error("text must be a string");
      }
      const prev = mockTextEdits.get(index) ?? {};
      mockTextEdits.set(index, { ...prev, [side]: text });
      const left = side === "left" ? text : (prev.left !== undefined ? prev.left : row.left);
      const right = side === "right" ? text : (prev.right !== undefined ? prev.right : row.right);
      const kind =
        left !== null && right !== null && left === right ? "equal" : row.kind;
      return {
        session: sessId,
        index,
        side,
        kind,
        rows: sourceRows.length,
      } as unknown as T;
    }
    case "text_apply_hunk": {
      // Wave-178: mock parity with Rust `text_apply_hunk` (copy-persist
      // path only). Take-side wins with no fallback: a present take side
      // fills both cells and flips the row to equal (identity preserved);
      // an absent take side (`null`) drops the row (FIXTEXT GAP-03).
      // Unknown sessions reject so the view falls back to the per-row
      // `text_apply_edit` replay instead of rendering stale rows.
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const start = numArg(args, ["start"], -1);
      const end = numArg(args, ["end"], -1);
      const dirStr = strArg(args, ["dir"], "");
      if (dirStr !== "left" && dirStr !== "right") {
        throw new Error(`unknown side '${dirStr}'`);
      }
      if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || end < 0 || start > end) {
        throw new Error(`invalid hunk range: start ${start} > end ${end}`);
      }
      let sess = mockTextSessions.get(sessId);
      if (sess === undefined) {
        if (sessId === "mock-text-1") {
          sess = registerFixtureTextSession(dumped.textRows, "", "");
        } else {
          throw new Error(`unknown text session '${sessId}'`);
        }
      }
      const maxIdx = sess.rows.reduce((m, r) => (r.index > m ? r.index : m), 0);
      if (sess.rows.length === 0) {
        throw new Error("cannot apply hunk to empty session");
      }
      if (start > maxIdx) {
        throw new Error(`row index ${start} out of range`);
      }
      const clampedEnd = Math.min(end, maxIdx);
      const nextRows: DumpedTextRow[] = [];
      let applied = 0;
      let total = 0;
      for (const row of sess.rows) {
        if (row.index < start || row.index > clampedEnd) {
          nextRows.push(row);
          continue;
        }
        total += 1;
        const take = dirStr === "left" ? row.left : row.right;
        const other = dirStr === "left" ? row.right : row.left;
        if (take !== null && take !== undefined && other !== null && other !== undefined) {
          applied += 1;
        }
        if (take === null || take === undefined) continue;
        nextRows.push({ index: row.index, kind: "equal", left: take, right: take, inline: [] });
      }
      let leftLines = 0;
      let rightLines = 0;
      let opCount = 0;
      let prevKind = "";
      for (const row of nextRows) {
        if (row.left !== null) leftLines += 1;
        if (row.right !== null) rightLines += 1;
        if (row.kind !== prevKind) {
          opCount += 1;
          prevKind = row.kind;
        }
      }
      mockTextSessions.set(sessId, {
        ...sess,
        rows: nextRows,
        leftLines,
        rightLines,
        opCount,
      });
      return {
        session: sessId,
        start,
        end: start + total - 1,
        dir: dirStr,
        applied,
        total,
        rows: nextRows.length,
      } as unknown as T;
    }
    case "text_restore_rows": {
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const rawRows = Array.isArray(args["rows"]) ? (args["rows"] as DumpedTextRow[]) : [];
      const prev = mockTextSessions.get(sessId);
      let leftLines = 0;
      let rightLines = 0;
      let opCount = 0;
      let prevKind = "";
      for (const r of rawRows) {
        if (r.left !== null) leftLines += 1;
        if (r.right !== null) rightLines += 1;
        if (r.kind !== prevKind) {
          opCount += 1;
          prevKind = r.kind;
        }
      }
      mockTextEdits.clear();
      mockTextSessions.set(sessId, {
        session: sessId,
        rows: rawRows,
        leftLines,
        rightLines,
        opCount,
        leftPath: prev?.leftPath ?? "",
        rightPath: prev?.rightPath ?? "",
        leftMeta: prev?.leftMeta,
        rightMeta: prev?.rightMeta,
      });
      return rawRows.length as unknown as T;
    }
    case "stat_paths": {
      const paths = Array.isArray(args["paths"]) ? (args["paths"] as string[]) : [];
      const results = await Promise.all(
        paths.map(async (p) => {
          const res = await readMockFile(p);
          if (!res) return null;
          return { bytes: res.bytes, mtimeUnix: res.mtimeUnix };
        }),
      );
      return results as unknown as T;
    }
    case "text_update_side": {
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const side = strArg(args, ["side"], "left");
      const newLines = Array.isArray(args["lines"]) ? (args["lines"] as string[]) : [];
      const prev =
        mockTextSessions.get(sessId) ??
        registerFixtureTextSession(dumped.textRows, "", "");
      const prevLeft: string[] = [];
      const prevRight: string[] = [];
      for (const r of prev.rows) {
        const patch = mockTextEdits.get(r.index);
        const lv = patch?.left !== undefined ? patch.left : r.left;
        const rv = patch?.right !== undefined ? patch.right : r.right;
        if (lv !== null) prevLeft.push(lv);
        if (rv !== null) prevRight.push(rv);
      }
      const leftLines = side === "left" ? newLines : prevLeft;
      const rightLines = side === "right" ? newLines : prevRight;
      const diffResult = buildMockDiffRows(leftLines, rightLines);
      mockTextEdits.clear();
      mockTextSessions.set(sessId, {
        ...prev,
        rows: diffResult.rows,
        leftLines: leftLines.length,
        rightLines: rightLines.length,
        opCount: diffResult.opCount,
      });
      return diffResult.rows.length as unknown as T;
    }
    case "text_save_side": {
      const sessId = strArg(args, ["session"], activeMockTextSessionId);
      const side = strArg(args, ["side"], "left");
      const targetPath = strArg(args, ["path"], "");
      const lower = targetPath.trim().toLowerCase();
      const isReadOnlyVfs =
        lower.startsWith("zip://") ||
        lower.startsWith("tar://") ||
        lower.startsWith("tgz://") ||
        lower.startsWith("bcss://") ||
        lower.includes(".zip#") ||
        lower.includes(".tar.gz#") ||
        lower.includes(".tgz#") ||
        lower.includes(".tar#") ||
        lower.includes(".bcss#");
      if (isReadOnlyVfs) {
        throw new Error(`cannot save to read-only VFS target '${targetPath}'`);
      }
      return {
        session: sessId,
        side,
        path: targetPath,
        lines: 10,
        bytes: 256,
      } as unknown as T;
    }
    case "folder_compare": {
      const masks = typeof args["masks"] === "string" ? (args["masks"] as string) : null;
      mockFolderMasks = masks;
      const parsed = parseMockMasks(masks);
      const nodes = dumped.folderNodes.filter((node) =>
        mockMasksAllow(parsed, node.relPath, node.isDir),
      );
      return {
        session: "mock-folder-1",
        leftRoot: strArg(args, ["left"], ""),
        rightRoot: strArg(args, ["right"], ""),
        total: nodes.length,
        truncated: false,
      } as unknown as T;
    }
    case "folder_get_tree": {
      const filter = strArg(args, ["filter"], "all");
      const parsed = parseMockMasks(mockFolderMasks);
      const entries = dumped.folderNodes
        .filter((node) => mockMasksAllow(parsed, node.relPath, node.isDir))
        .filter((entry) => {
          if (filter === "all") return true;
          if (filter === "changed") return entry.status !== "same";
          return entry.status === filter;
        })
        .sort((a, b) => {
          const rank = (s: string): number => (s === "different" || s === "newerLeft" || s === "newerRight" ? 0 : s === "same" ? 1 : 2);
          const dr = rank(a.status) - rank(b.status);
          return dr !== 0 ? dr : a.relPath.localeCompare(b.relPath);
        });
      const total = entries.length;
      const start = Math.min(numArg(args, ["start"], 0), total);
      const limit = Math.min(numArg(args, ["limit"], 50), 500);
      return {
        session: "mock-folder-1",
        start,
        total,
        filter,
        entries: entries.slice(start, start + limit),
      } as unknown as T;
    }
    case "folder_cancel": {
      return {
        session: strArg(args, ["session"], "mock-folder-1"),
        cancelled: true,
      } as unknown as T;
    }
    case "folder_copy_entry": {
      return {
        session: strArg(args, ["session"], "mock-folder-1"),
        relPath: strArg(args, ["rel_path", "relPath"], ""),
        action: strArg(args, ["dir"], "leftToRight"),
        bytesAffected: 128,
      } as unknown as T;
    }
    case "folder_delete_entry": {
      return {
        session: strArg(args, ["session"], "mock-folder-1"),
        relPath: strArg(args, ["rel_path", "relPath"], ""),
        action: `delete:${strArg(args, ["side"], "left")}`,
        bytesAffected: 128,
      } as unknown as T;
    }
    case "table_apply_edit": {
      return {
        sessionId: strArg(args, ["session", "sessionId"], "mock-table-1"),
        side: strArg(args, ["side"], "left"),
        row: numArg(args, ["row"], 0),
        col: numArg(args, ["col"], 0),
        value: strArg(args, ["value"], ""),
      } as unknown as T;
    }
    case "table_save_side": {
      const targetPath = strArg(args, ["path"], "");
      const lower = targetPath.trim().toLowerCase();
      if (
        lower.startsWith("zip://") ||
        lower.startsWith("tar://") ||
        lower.startsWith("tgz://") ||
        lower.startsWith("bcss://") ||
        lower.includes(".zip#") ||
        lower.includes(".tar.gz#") ||
        lower.includes(".tgz#") ||
        lower.includes(".tar#") ||
        lower.includes(".bcss#")
      ) {
        throw new Error(`cannot save directly to read-only VFS URI '${targetPath}'`);
      }
      return {
        sessionId: strArg(args, ["session", "sessionId"], "mock-table-1"),
        side: strArg(args, ["side"], "left"),
        path: targetPath,
        rowsWritten: dumped.tableCells.totalRowsL,
        bytesWritten: 256,
      } as unknown as T;
    }
    case "table_compare": {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      const leftPath = strArg(a, ["left"], "");
      const rightPath = strArg(a, ["right"], "");
      if (extractMockLogicalExtension(leftPath) === "xlsx" || extractMockLogicalExtension(rightPath) === "xlsx") {
        const reqSheet = typeof a["sheet"] === "string" && a["sheet"].trim() ? a["sheet"].trim() : "Summary";
        const sheets = ["Summary", "Q1 Revenue"];
        const activeSheet = sheets.includes(reqSheet) ? reqSheet : "Summary";
        mockActiveXlsxSheet = activeSheet;
        const isQ1 = activeSheet === "Q1 Revenue";
        return {
          sessionId: `mock-table-xlsx-${activeSheet}`,
          leftRows: isQ1 ? 3 : 2,
          rightRows: isQ1 ? 4 : 2,
          leftCols: 3,
          rightCols: 3,
          equal: !isQ1,
          byKey: false,
          diffRows: isQ1 ? 2 : 0,
          keyColumns: [],
          leftSheets: sheets,
          rightSheets: sheets,
          activeSheet,
        } as unknown as T;
      }
      const cells = ("_mockCells" in a && a["_mockCells"])
        ? (a["_mockCells"] as DumpedTableCells)
        : dumped.tableCells;
      const ignoreCs = a["ignoreCase"] === true || a["ignore_case"] === true;
      const ignoreWs = a["ignoreSpace"] === true || a["ignore_space"] === true;
      const normCell = (cell: string): string => {
        let s = ignoreWs ? cell.replace(/\s+/g, " ").trim() : cell;
        if (ignoreCs) s = s.toLowerCase();
        return s;
      };
      const common = Math.min(cells.rowsL.length, cells.rowsR.length);
      let mismatches = 0;
      for (let i = 0; i < common; i += 1) {
        const rowA = cells.rowsL[i];
        const rowB = cells.rowsR[i];
        if (rowA.length !== rowB.length || rowA.some((v, c) => normCell(v) !== normCell(rowB[c]))) mismatches += 1;
      }
      const diffRows =
        mismatches + Math.abs(cells.rowsL.length - cells.rowsR.length);
      return {
        sessionId: "mock-table-1",
        leftRows: cells.totalRowsL,
        rightRows: cells.totalRowsR,
        leftCols: cells.leftCols,
        rightCols: cells.rightCols,
        equal: diffRows === 0 && cells.rowsL.length === cells.rowsR.length,
        byKey: false,
        diffRows,
        keyColumns: [],
      } as unknown as T;
    }
    case "table_get_page": {
      const sessId = strArg(args, ["session", "sessionId"], "mock-table-1");
      if (sessId.startsWith("mock-table-xlsx-")) {
        const sheetName = sessId.slice("mock-table-xlsx-".length) || mockActiveXlsxSheet;
        const isQ1 = sheetName === "Q1 Revenue";
        const header = isQ1 ? ["Region", "Units", "Revenue"] : ["Metric", "Value", "Status"];
        const rowsL = isQ1
          ? [["APAC", "120", "24000"], ["EMEA", "95", "19000"], ["NA", "210", "42000"]]
          : [["Regions", "3", "Active"], ["Currency", "USD", "Locked"]];
        const rowsR = isQ1
          ? [["APAC", "120", "24000"], ["EMEA", "112", "22400"], ["NA", "210", "42000"], ["LATAM", "45", "9000"]]
          : [["Regions", "3", "Active"], ["Currency", "USD", "Locked"]];
        return {
          sessionId: sessId,
          startRow: 0,
          limit: 100,
          startCol: 0,
          colLimit: 20,
          headerL: header,
          headerR: header,
          rowsL,
          rowsR,
          totalRowsL: rowsL.length,
          totalRowsR: rowsR.length,
          totalCols: 3,
          truncated: false,
        } as unknown as T;
      }
      const cells = dumped.tableCells;
      const startRow = Math.min(numArg(args, ["start_row", "startRow"], 0), cells.totalRowsL);
      const limit = Math.min(numArg(args, ["limit"], 100), 1000);
      const startCol = numArg(args, ["start_col", "startCol"], 0);
      const colLimit = Math.min(numArg(args, ["col_limit", "colLimit"], 20), 128);
      const sliceCols = (row: readonly string[]): readonly string[] =>
        row.slice(startCol, startCol + colLimit);
      const rowsL = cells.rowsL.slice(startRow, startRow + limit).map(sliceCols);
      const rowsR = cells.rowsR.slice(startRow, startRow + limit).map(sliceCols);
      const rowsRemain =
        startRow + limit < cells.totalRowsL || startRow + limit < cells.totalRowsR;
      return {
        sessionId: "mock-table-1",
        startRow,
        limit,
        startCol,
        colLimit,
        headerL: cells.header.slice(startCol, startCol + colLimit),
        headerR: cells.headerR.slice(startCol, startCol + colLimit),
        rowsL,
        rowsR,
        totalRowsL: cells.totalRowsL,
        totalRowsR: cells.totalRowsR,
        totalCols: cells.totalCols,
        truncated: rowsRemain || startCol + colLimit < cells.totalCols,
      } as unknown as T;
    }
    case "table_find": {
      // Wave-66G: numeric-aware find — substring win, else exact f64 equality (mirrors the exact-equality half of cells_equal_with_tolerance with no tolerance: find carries none).
      const query = strArg(args, ["query"], "");
      if (query === "") return [] as unknown as T;
      const matches = (cell: string): boolean => {
        if (cell.includes(query)) return true;
        const q = query.trim();
        const c = cell.trim();
        if (q === "" || c === "") return false;
        if (/^[+-]?0[xXbBoO]/.test(q) || /^[+-]?0[xXbBoO]/.test(c)) return false;
        const qn = Number(q);
        const cn = Number(c);
        return Number.isFinite(qn) && Number.isFinite(cn) && qn === cn;
      };
      // Mock-only: searches the loaded window (first 100 fixture rows, the
      // ROW_PAGE TableView pages) so IPC hits match the fallback localScan;
      // IPC knows nothing about visibility (the view filters hidden cols).
      const cells = dumped.tableCells;
      const hits: { side: string; row: number; col: number; value: string }[] = [];
      const sides: ReadonlyArray<{ side: string; rows: ReadonlyArray<readonly string[]> }> = [
        { side: "left", rows: cells.rowsL.slice(0, 100) },
        { side: "right", rows: cells.rowsR.slice(0, 100) },
      ];
      for (const { side, rows } of sides) {
        for (let r = 0; r < rows.length; r += 1) {
          const row = rows[r];
          for (let c = 0; c < row.length; c += 1) {
            if (matches(row[c])) {
              if (hits.length >= 100) return hits as unknown as T;
              hits.push({ side, row: r, col: c, value: row[c] });
            }
          }
        }
      }
      return hits as unknown as T;
    }
    case "sync_plan": {
      // Mock-only deterministic plan from the bundled engine folder
      // fixtures (engine default direction: left wins). Real semantics
      // belong to the Rust engine; this branch only lets the SyncView
      // spec prove the full plan -> apply loop without touching disk.
      const rawOpts = (args["opts"] && typeof args["opts"] === "object" ? args["opts"] : args) as
        | Record<string, unknown>
        | undefined;
      const direction = typeof rawOpts?.["direction"] === "string" ? rawOpts["direction"] : "LeftToRight";
      const isRightToLeft = direction === "RightToLeft";

      const steps = dumped.folderNodes
        .filter((node) => node.status !== "same")
        .map((node) => ({
          rel_path: node.relPath,
          is_dir: node.isDir,
          action: isRightToLeft
            ? (node.right === null ? "DeleteLeft" : "CopyToLeft")
            : (node.left === null ? "CopyToLeft" : "CopyToRight"),
        }));
      return { steps, skipped: [], truncated: false } as unknown as T;
    }
    case "sync_apply": {
      const passedPlan = args["plan"] as { steps?: ReadonlyArray<{ action?: string }> } | undefined;
      const fallbackSteps = dumped.folderNodes
        .filter((node) => node.status !== "same")
        .map((node) => ({
          rel_path: node.relPath,
          is_dir: node.isDir,
          action: node.left === null ? "CopyToLeft" : "CopyToRight",
        }));
      const steps = Array.isArray(passedPlan?.steps) ? passedPlan.steps : fallbackSteps;
      let copies = 0;
      let deletes = 0;
      for (const step of steps) {
        if (step.action === "DeleteRight" || step.action === "DeleteLeft") deletes += 1;
        else copies += 1;
      }
      const dry = args["dry_run"] === true || args["dryRun"] === true;
      return {
        dryRun: dry,
        copied: dry ? 0 : copies,
        deleted: dry ? 0 : deletes,
        plannedCopies: dry ? copies : 0,
        plannedDeletes: dry ? deletes : 0,
        failed: [],
      } as unknown as T;
    }
    case "picture_compare": {
      const leftPath = strArg(args, ["left"], "");
      const rightPath = strArg(args, ["right"], "");
      const isHeatmap = leftPath.includes("heatmap") || rightPath.includes("heatmap");
      return {
        receipt: "mock-picture-1",
        identical: false,
        format: "png",
        widthL: isHeatmap ? 32 : 64,
        heightL: isHeatmap ? 32 : 64,
        widthR: isHeatmap ? 32 : 64,
        heightR: isHeatmap ? 32 : 64,
        sizeL: isHeatmap ? 104 : 4096,
        sizeR: isHeatmap ? 117 : 4100,
        score: isHeatmap ? 0.9375 : 0.997,
        differingBytes: 12,
        totalBytes: 4100,
        samples: [
          { offset: 101, left: 12, right: 13 },
          { offset: 202, left: 200, right: 201 },
        ],
        truncated: false,
        ...(isHeatmap
          ? {
              pixelDecoded: true,
              differingPixels: 64,
              totalPixels: 1024,
              bbox: [10, 10, 17, 17],
              heatmapPngBase64:
                "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAIElEQVR42mOQ07T+TwlmGIYG3FFTw4tHDRgZBozAvAAAeb+qkMRtbhYAAAAASUVORK5CYII=",
            }
          : {}),
      } as unknown as T;
    }
    case "audio_compare": {
      const tol = typeof args["tolerance"] === "number" ? args["tolerance"] : 0;
      const leftPath = strArg(args, ["left"], "");
      const rightPath = strArg(args, ["right"], "");
      const isMp3 = extractMockLogicalExtension(leftPath) === "mp3" || extractMockLogicalExtension(rightPath) === "mp3";
      return {
        receipt: "mock-audio-1",
        identical: false,
        configMismatch: false,
        sampleRateL: 44100,
        sampleRateR: 44100,
        channelsL: isMp3 ? 1 : 2,
        channelsR: isMp3 ? 1 : 2,
        durationL: isMp3 ? 0.25 : 1.0,
        durationR: isMp3 ? 0.25 : 1.0,
        tolerance: tol,
        windowsTotal: isMp3 ? 25 : 100,
        windowsDiffering: 3,
        firstDiffAt: 0.12,
        score: isMp3 ? 0.88 : 0.97,
        diffWindows: [
          { window: 12, atSeconds: 0.12 },
          { window: 45, atSeconds: 0.45 },
          { window: 78, atSeconds: 0.78 },
        ],
        truncated: false,
        ...(isMp3
          ? {
              audioFormat: "MP3",
              tagDiffs: [
                { field: "Title", left: "Parity Track v1", right: "Parity Track v2", status: "different" },
                { field: "Album", left: "Release 0.5", right: "Release 0.6", status: "different" },
                { field: "Artist", left: "AutoCompare Studio", right: "AutoCompare Studio", status: "same" },
              ],
            }
          : {}),
      } as unknown as T;
    }
    case "hex_compare": {
      const res: HexSummary = {
        sessionId: "mock-hex-1",
        leftSize: 64,
        rightSize: 64,
        equal: false,
        firstDiff: 8,
      };
      return res as unknown as T;
    }
    case "hex_get_page": {
      const sessionId = strArg(args, ["session", "sessionId"], "mock-hex-1");
      const offset = numArg(args, ["offset"], 0);
      const reqLen = numArg(args, ["len"], 64);
      const len = Math.min(reqLen, 4096);
      const fullLeft = Array.from({ length: 64 }, (_, i) => i);
      const fullRight = Array.from({ length: 64 }, (_, i) => (i === 8 ? 0xff : i));
      const left = offset >= 64 ? [] : fullLeft.slice(offset, offset + len);
      const right = offset >= 64 ? [] : fullRight.slice(offset, offset + len);
      const res: HexPage = {
        sessionId,
        offset,
        len,
        left,
        right,
        total: 64,
        truncated: false,
      };
      return res as unknown as T;
    }
    case "hex_find": {
      const fromOffset = numArg(args, ["from_offset", "fromOffset"], 0);
      const needleHex = strArg(args, ["needle_hex", "needleHex", "needle"], "")
        .replace(/\s+/g, "")
        .toLowerCase();
      if (!needleHex) return null as unknown as T;
      const fullLeft = Array.from({ length: 64 }, (_, i) => i);
      const bytes: number[] = [];
      for (let i = 0; i + 1 < needleHex.length; i += 2) {
        const val = parseInt(needleHex.slice(i, i + 2), 16);
        if (Number.isNaN(val)) return null as unknown as T;
        bytes.push(val);
      }
      if (bytes.length === 0) return null as unknown as T;
      outer: for (let i = Math.max(0, fromOffset); i + bytes.length <= fullLeft.length; i += 1) {
        for (let j = 0; j < bytes.length; j += 1) {
          if (fullLeft[i + j] !== bytes[j]) continue outer;
        }
        const res: number | null = i;
        return res as unknown as T;
      }
      if (fromOffset <= 8 && (needleHex === "08" || needleHex === "ff" || bytes.includes(8) || bytes.includes(0xff))) {
        const res: number | null = 8;
        return res as unknown as T;
      }
      const res: number | null = null;
      return res as unknown as T;
    }
    case "hex_apply_edit": {
      const sessionId = strArg(args, ["session", "sessionId"], "mock-hex-1");
      const side = strArg(args, ["side"], "left");
      const offset = numArg(args, ["offset"], 0);
      const value = numArg(args, ["value"], 0) & 0xff;
      return {
        sessionId,
        side,
        offset,
        value,
        pendingEdits: 1,
      } as unknown as T;
    }
    case "hex_save_side": {
      const sessionId = strArg(args, ["session", "sessionId"], "mock-hex-1");
      const side = strArg(args, ["side"], "left");
      const path = strArg(args, ["path"], "");
      const lower = path.trim().toLowerCase();
      if (
        lower.startsWith("zip://") ||
        lower.startsWith("tar://") ||
        lower.startsWith("tgz://") ||
        lower.startsWith("bcss://") ||
        lower.includes(".zip#") ||
        lower.includes(".tar.gz#") ||
        lower.includes(".tgz#") ||
        lower.includes(".tar#") ||
        lower.includes(".bcss#")
      ) {
        throw new Error(`cannot save directly to read-only VFS URI '${path}'`);
      }
      return {
        sessionId,
        side,
        path,
        bytesWritten: 64,
        editsApplied: 1,
      } as unknown as T;
    }
    case "merge_text_plan": {
      const res: TextMergePlan = {
        conflicts: [
          {
            id: 1,
            base: ["base line"],
            left: ["left line"],
            right: ["right line"],
          },
        ],
        conflictCount: 1,
        cleanBlockCount: 2,
        hasConflicts: true,
      };
      return res as unknown as T;
    }
    case "merge_text_apply": {
      const res: TextMergeApplyReport = {
        outPath: strArg(args, ["outPath", "out_path"], "/tmp/merged.txt"),
        writtenLines: 3,
        conflictCount: 1,
        resolvedCount: 1,
        unresolvedCount: 0,
        hasConflictMarkers: false,
      };
      return res as unknown as T;
    }
    case "merge_folder_plan": {
      const steps: TreeMergeStep[] = dumped.folderNodes
        .filter((node) => node.status !== "same")
        .map((node, idx) => ({
          rel_path: node.relPath,
          action: node.isDir
            ? "MakeDir"
            : node.left === null
              ? "TakeRight"
              : node.right === null
                ? "TakeLeft"
                : idx % 3 === 0
                  ? "Conflict"
                  : "MergedText",
          merged: null,
        }));
      const conflicts = steps.filter((s) => s.action === "Conflict").map((s) => s.rel_path);
      const res: TreeMergePlan = { steps, conflicts, skipped: [] };
      return res as unknown as T;
    }
    case "merge_folder_apply": {
      const outPath = strArg(args, ["out_path", "outPath"], "/tmp/merged-folder");
      const rawPlan = args["plan"] as TreeMergePlan | undefined;
      const steps = Array.isArray(rawPlan?.steps) ? rawPlan.steps : [];
      const conflicts = Array.isArray(rawPlan?.conflicts) ? rawPlan.conflicts : [];
      const dirsCreated = steps.filter((s) => s.action === "MakeDir").length;
      const written = steps.filter((s) => s.action !== "MakeDir" && s.action !== "Conflict").length;
      const res: FolderMergeApplyReport = {
        outPath,
        written,
        dirsCreated,
        conflictCount: conflicts.length,
        conflictPaths: conflicts,
        failed: [],
      };
      return res as unknown as T;
    }
    case "script_run": {
      const raw = strArg(args, ["script"], "");
      const dryRun = args["dry_run"] === true || args["dryRun"] === true;
      if (!raw.trim()) throw new Error("script must not be empty");
      const logs: Array<{ line: number; command: string; status: string; message: string }> = [];
      let steps = 0;
      raw.split(/\r?\n/).forEach((line, idx) => {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith("//")) return;
        steps += 1;
        const cmd = trimmed.split(/\s+/)[0].toLowerCase();
        const known = ["load", "filter", "criteria", "compare", "sync", "text-report", "folder-report"];
        if (!known.includes(cmd)) {
          logs.push({ line: idx + 1, command: trimmed, status: "error", message: `unknown script command '${cmd}'` });
        } else {
          logs.push({
            line: idx + 1,
            command: trimmed,
            status: dryRun && (cmd === "text-report" || cmd === "folder-report") ? "skipped" : "ok",
            message: `Executed ${cmd}${dryRun ? " (dry-run)" : ""}`,
          });
        }
      });
      const ok = logs.every((l) => l.status !== "error");
      return { ok, stepsExecuted: steps, dryRun, elapsedMs: 12, logs, outputs: [] } as unknown as T;
    }
    case "open_external_url": {
      const url = strArg(args, ["url"], "").trim();
      if (!url.startsWith("https://")) {
        throw new Error("only https:// external URLs are permitted");
      }
      return null as unknown as T;
    }
    case "updater_check": {
      const rawManifest = strArg(args, ["manifest_json", "manifestJson"], "").trim();
      const curVer = "1.1.1";
      const ghHost = "github.com";
      const slug = "Radical-AI-Tech/autocompare";
      const endpointUrl = `https://${ghHost}/${slug}/releases/latest/download/latest.json`;
      if (!rawManifest) {
        return {
          currentVersion: curVer,
          latestVersion: curVer,
          updateAvailable: false,
          pubDate: "",
          notes: "",
          platform: "darwin-universal",
          downloadUrl: "",
          sha256: "",
          signed: false,
          releaseUrl: `https://${ghHost}/${slug}/releases/latest`,
          endpointUrl,
        } as unknown as T;
      }
      const parsed = JSON.parse(rawManifest) as {
        version?: string;
        notes?: string;
        pub_date?: string;
        release_url?: string;
        platforms?: Record<string, { url?: string; sha256?: string; signature?: string }>;
      };
      const latestVer = String(parsed.version ?? curVer).replace(/^v/, "");
      const cmp = latestVer.localeCompare(curVer, undefined, { numeric: true, sensitivity: "base" });
      const plat = parsed.platforms?.["darwin-universal"] ?? parsed.platforms?.["darwin-aarch64"];
      return {
        currentVersion: curVer,
        latestVersion: latestVer,
        updateAvailable: cmp > 0,
        pubDate: parsed.pub_date ?? "",
        notes: parsed.notes ?? "",
        platform: "darwin-universal",
        downloadUrl: plat?.url ?? "",
        sha256: plat?.sha256 ?? "",
        signed: Boolean(plat?.signature),
        releaseUrl: parsed.release_url ?? `https://${ghHost}/${slug}/releases/tag/v${latestVer}`,
        endpointUrl,
      } as unknown as T;
    }
    case "updater_verify_sha256": {
      const filePath = strArg(args, ["file_path", "filePath"], "");
      const expected = strArg(args, ["expected_sha256", "expectedSha256"], "")
        .replace(/^sha256:/i, "")
        .toLowerCase();
      return {
        path: filePath,
        expectedSha256: expected,
        actualSha256: expected,
        verified: expected.length === 64,
      } as unknown as T;
    }
    default:
      return Promise.resolve([] as unknown as T);
  }
}
