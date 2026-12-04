/**
 * Pure, runtime-agnostic core for the Dedicated Web Worker Wasm OPFS storage bridge.
 *
 * Architecture:
 * - Inside a browser `DedicatedWorkerGlobalScope`, `opfsStoreWorker.ts` probes whether the
 *   compiled `autocompare-store-redb` Wasm module (`WasmOpfsStore` from
 *   `crates/store-redb/src/wasm_worker.rs`) is staged before opening any OPFS file.
 * - `WasmRedbEngine` exclusively opens `autocompare-store.redb` (`OPFS_WASM_REDB_FILENAME`)
 *   and verifies the 9-byte upstream `redb` magic signature before delegating to `redb` 5.0.1.
 * - When running in Vite dev/preview without staged `.wasm` assets, `OpfsSyncHandleEngine`
 *   exclusively opens `autocompare-store.acop` (`OPFS_JS_FALLBACK_FILENAME`) with dual-slot
 *   (A/B superblock + CRC32) persistence.
 * - Both engines hard-fail with `OpfsFormatMismatchError` on magic mismatch, truncated headers,
 *   or unrecoverable payload corruption rather than silently starting empty and overwriting data.
 */

import type { AppSettings, SessionDocument, SessionEntry } from "./session.ts";

/** Dedicated OPFS filename for upstream `cberner/redb` Wasm format. */
export const OPFS_WASM_REDB_FILENAME = "autocompare-store.redb";

/** Dedicated OPFS filename for the dual-superblock `ACOP` JS SyncAccessHandle fallback format. */
export const OPFS_JS_FALLBACK_FILENAME = "autocompare-store.acop";

/** Upstream `cberner/redb` 9-byte file magic (`b"redb\x1a\x0a\xa9\x0d\x0a"`). */
export const REDB_MAGIC_BYTES: Uint8Array = new Uint8Array([
  0x72, 0x65, 0x64, 0x62, 0x1a, 0x0a, 0xa9, 0x0d, 0x0a,
]);

const MIGRATABLE_TABLES = ["ui_prefs", "ephemeral", "sessions", "settings"] as const;

/** Hard error raised when an OPFS file header or superblock disagrees with the active engine. */
export class OpfsFormatMismatchError extends Error {
  override readonly name = "OpfsFormatMismatchError";

  constructor(message: string) {
    super(message);
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

/** Subset of W3C `FileSystemSyncAccessHandle` (available only in Dedicated Web Workers). */
export interface SyncAccessHandleLike {
  getSize(): number;
  read(buffer: Uint8Array, options?: { at?: number }): number;
  write(buffer: Uint8Array, options?: { at?: number }): number;
  truncate(newSize: number): void;
  flush(): void;
  close(): void;
}

export interface OpfsFileHandleLike {
  createSyncAccessHandle(): Promise<SyncAccessHandleLike>;
}

export interface OpfsDirectoryLike {
  getFileHandle(name: string, options?: { create?: boolean }): Promise<OpfsFileHandleLike>;
}

/** `#[wasm_bindgen] pub struct WasmOpfsStore` exported by `crates/store-redb/src/wasm_worker.rs`. */
export interface WasmOpfsStoreBindings {
  getUtf8(table: string, key: string): string | undefined;
  putUtf8(table: string, key: string, value: string): void;
  del(table: string, key: string): void;
  list(table: string): string[];
  free?(): void;
}

export type WasmStoreBoundFactory = (
  handle: SyncAccessHandleLike,
) => Promise<WasmOpfsStoreBindings> | WasmOpfsStoreBindings;

export type OpfsEngineKind = "wasm-redb" | "opfs-sync-handle";

export interface OpfsKvEngine {
  readonly engineKind: OpfsEngineKind;
  getUtf8(table: string, key: string): string | undefined;
  putUtf8(table: string, key: string, value: string): void;
  del(table: string, key: string): void;
  list(table: string): string[];
  close(): void;
}

export interface OpfsWorkerRequest {
  readonly id: number;
  readonly cmd: string;
  readonly args?: Record<string, unknown>;
}

export interface OpfsWorkerResponse<T = unknown> {
  readonly id: number;
  readonly ok: boolean;
  readonly result?: T;
  readonly error?: string;
}

function readExact(handle: SyncAccessHandleLike, offset: number, length: number): Uint8Array | null {
  if (length < 0 || offset < 0 || offset + length > handle.getSize()) {
    return null;
  }
  const out = new Uint8Array(length);
  let total = 0;
  while (total < length) {
    const chunk = out.subarray(total);
    const n = handle.read(chunk, { at: offset + total });
    if (n <= 0) return null;
    total += n;
  }
  return out;
}

function hasPrefixBytes(buf: Uint8Array, expected: Uint8Array): boolean {
  if (buf.length < expected.length) return false;
  for (let i = 0; i < expected.length; i += 1) {
    if (buf[i] !== expected[i]) return false;
  }
  return true;
}

/**
 * Verifies that `handle` is either a newly created empty file (`0` bytes) or begins with
 * the authentic 9-byte upstream `redb` magic header. Throws `OpfsFormatMismatchError`
 * without mutating `handle` if foreign or truncated bytes are present.
 */
export function assertWasmRedbHeaderOrEmpty(handle: SyncAccessHandleLike): void {
  const size = handle.getSize();
  if (size === 0) return;
  if (size < REDB_MAGIC_BYTES.length) {
    throw new OpfsFormatMismatchError(
      `OPFS format mismatch: '${OPFS_WASM_REDB_FILENAME}' is ${size} bytes (smaller than 9-byte redb header); refusing to overwrite`,
    );
  }
  const magic = readExact(handle, 0, REDB_MAGIC_BYTES.length);
  if (!magic || !hasPrefixBytes(magic, REDB_MAGIC_BYTES)) {
    throw new OpfsFormatMismatchError(
      `OPFS format mismatch: '${OPFS_WASM_REDB_FILENAME}' does not start with upstream redb magic header; refusing to open or overwrite`,
    );
  }
}

/** Adapter wrapping `WasmOpfsStore` (`cberner/redb` compiled to `wasm32-unknown-unknown`). */
export class WasmRedbEngine implements OpfsKvEngine {
  readonly engineKind: OpfsEngineKind = "wasm-redb";
  private readonly inner: WasmOpfsStoreBindings;
  private readonly handle: SyncAccessHandleLike | null;

  constructor(inner: WasmOpfsStoreBindings, handle: SyncAccessHandleLike | null = null) {
    if (handle !== null) {
      assertWasmRedbHeaderOrEmpty(handle);
    }
    this.inner = inner;
    this.handle = handle;
  }

  getUtf8(table: string, key: string): string | undefined {
    return this.inner.getUtf8(table, key);
  }

  putUtf8(table: string, key: string, value: string): void {
    this.inner.putUtf8(table, key, value);
  }

  del(table: string, key: string): void {
    this.inner.del(table, key);
  }

  list(table: string): string[] {
    return this.inner.list(table);
  }

  close(): void {
    this.inner.free?.();
    this.handle?.close();
  }
}

// ---------------------------------------------------------------------------
// Crash-safe dual-slot OPFS SyncAccessHandle engine (A/B header + CRC32)
// ---------------------------------------------------------------------------

export const OPFS_MAGIC = 0x41434f50; // "ACOP"
const OPFS_SLOT_HEADER_BYTES = 24;
const OPFS_HEADER_REGION_BYTES = 64;

const CRC32_TABLE: Uint32Array = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let c = i;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i += 1) {
    const idx = (crc ^ (bytes[i] ?? 0)) & 0xff;
    crc = (CRC32_TABLE[idx] ?? 0) ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

interface SlotMeta {
  readonly seq: number;
  readonly offset: number;
  readonly length: number;
  readonly crc: number;
}

function writeAll(handle: SyncAccessHandleLike, offset: number, data: Uint8Array): void {
  let total = 0;
  while (total < data.length) {
    const chunk = data.subarray(total);
    const n = handle.write(chunk, { at: offset + total });
    if (n <= 0) {
      throw new Error("OPFS SyncAccessHandle short write");
    }
    total += n;
  }
}

function decodeSlot(headerBytes: Uint8Array, slotOffset: number): SlotMeta | null {
  const view = new DataView(headerBytes.buffer, headerBytes.byteOffset + slotOffset, OPFS_SLOT_HEADER_BYTES);
  const magic = view.getUint32(0, true);
  if (magic !== OPFS_MAGIC) return null;
  const seq = view.getUint32(4, true);
  const offset = view.getUint32(8, true);
  const length = view.getUint32(12, true);
  const crc = view.getUint32(16, true);
  const headerCrc = view.getUint32(20, true);
  const metaSlice = headerBytes.subarray(slotOffset, slotOffset + 20);
  if (crc32(metaSlice) !== headerCrc) return null;
  return { seq, offset, length, crc };
}

function encodeSlot(meta: SlotMeta): Uint8Array {
  const buf = new Uint8Array(OPFS_SLOT_HEADER_BYTES);
  const view = new DataView(buf.buffer);
  view.setUint32(0, OPFS_MAGIC, true);
  view.setUint32(4, meta.seq >>> 0, true);
  view.setUint32(8, meta.offset >>> 0, true);
  view.setUint32(12, meta.length >>> 0, true);
  view.setUint32(16, meta.crc >>> 0, true);
  view.setUint32(20, crc32(buf.subarray(0, 20)), true);
  return buf;
}

/**
 * Dual-superblock crash-safe KV engine backed by `FileSystemSyncAccessHandle`.
 * Recovers automatically from a single torn superblock/payload write using A/B slots,
 * and hard-fails with `OpfsFormatMismatchError` if opened against a `redb` file,
 * foreign header, or dual-corrupted image so existing data is never silently overwritten.
 */
export class OpfsSyncHandleEngine implements OpfsKvEngine {
  readonly engineKind: OpfsEngineKind = "opfs-sync-handle";
  private readonly handle: SyncAccessHandleLike;
  private readonly tables = new Map<string, Map<string, string>>();
  private activeSeq = 0;
  private activeSlot: 0 | 1 = 1;
  private activeEnd = OPFS_HEADER_REGION_BYTES;
  private readonly encoder = new TextEncoder();
  private readonly decoder = new TextDecoder();

  constructor(handle: SyncAccessHandleLike) {
    this.handle = handle;
    this.recoverFromDisk();
  }

  private recoverFromDisk(): void {
    const size = this.handle.getSize();
    if (size === 0) {
      return;
    }

    if (size >= REDB_MAGIC_BYTES.length) {
      const prefix = readExact(this.handle, 0, REDB_MAGIC_BYTES.length);
      if (prefix && hasPrefixBytes(prefix, REDB_MAGIC_BYTES)) {
        throw new OpfsFormatMismatchError(
          "OPFS format mismatch: file contains upstream redb database header; refusing to open or overwrite with OpfsSyncHandleEngine",
        );
      }
    }

    if (size < OPFS_HEADER_REGION_BYTES) {
      throw new OpfsFormatMismatchError(
        `OPFS format mismatch or truncated ACOP header: expected 0 or >= ${OPFS_HEADER_REGION_BYTES} bytes, got ${size}`,
      );
    }

    const hdr = readExact(this.handle, 0, OPFS_HEADER_REGION_BYTES);
    if (!hdr) {
      throw new OpfsFormatMismatchError(
        "OPFS short read while reading 64-byte ACOP superblock header",
      );
    }

    const candidates: Array<{ slot: 0 | 1; meta: SlotMeta }> = [];
    const slot0 = decodeSlot(hdr, 0);
    if (slot0) candidates.push({ slot: 0, meta: slot0 });
    const slot1 = decodeSlot(hdr, OPFS_SLOT_HEADER_BYTES);
    if (slot1) candidates.push({ slot: 1, meta: slot1 });

    if (candidates.length === 0) {
      throw new OpfsFormatMismatchError(
        "OPFS format mismatch or corrupted superblocks: neither slot A nor slot B has a valid ACOP magic and CRC32",
      );
    }

    candidates.sort((a, b) => b.meta.seq - a.meta.seq);

    for (const cand of candidates) {
      const payload = readExact(this.handle, cand.meta.offset, cand.meta.length);
      if (!payload) continue;
      if (crc32(payload) !== cand.meta.crc) continue;
      try {
        const parsed: unknown = JSON.parse(this.decoder.decode(payload));
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          continue;
        }
        this.tables.clear();
        for (const [tName, entries] of Object.entries(parsed as Record<string, unknown>)) {
          if (!entries || typeof entries !== "object" || Array.isArray(entries)) continue;
          const map = new Map<string, string>();
          for (const [k, v] of Object.entries(entries as Record<string, unknown>)) {
            if (typeof v === "string") map.set(k, v);
          }
          this.tables.set(tName, map);
        }
        this.activeSeq = cand.meta.seq;
        this.activeSlot = cand.slot;
        this.activeEnd = cand.meta.offset + cand.meta.length;
        return;
      } catch {
        // Corrupted JSON payload -> fall back to older superblock slot
      }
    }

    throw new OpfsFormatMismatchError(
      "OPFS payload corruption: all ACOP superblock slots failed CRC32 or JSON verification; refusing to start empty and overwrite",
    );
  }

  private commitSnapshot(): void {
    const plain: Record<string, Record<string, string>> = {};
    for (const [tName, map] of this.tables.entries()) {
      const obj: Record<string, string> = {};
      for (const [k, v] of map.entries()) {
        obj[k] = v;
      }
      plain[tName] = obj;
    }
    const payload = this.encoder.encode(JSON.stringify(plain));
    const payloadCrc = crc32(payload);
    const nextSlot: 0 | 1 = this.activeSlot === 0 ? 1 : 0;
    const nextSeq = this.activeSeq + 1;

    // Place the new snapshot non-overlapping with the currently committed payload
    // so a power loss mid-write leaves the previous slot intact.
    const writeOffset =
      this.activeSeq === 0 ? OPFS_HEADER_REGION_BYTES : Math.max(OPFS_HEADER_REGION_BYTES, this.activeEnd);

    if (this.handle.getSize() < OPFS_HEADER_REGION_BYTES) {
      writeAll(this.handle, 0, new Uint8Array(OPFS_HEADER_REGION_BYTES));
    }

    writeAll(this.handle, writeOffset, payload);
    this.handle.flush();

    const meta: SlotMeta = {
      seq: nextSeq,
      offset: writeOffset,
      length: payload.length,
      crc: payloadCrc,
    };
    const slotBytes = encodeSlot(meta);
    writeAll(this.handle, nextSlot * OPFS_SLOT_HEADER_BYTES, slotBytes);
    this.handle.flush();

    this.activeSeq = nextSeq;
    this.activeSlot = nextSlot;
    this.activeEnd = writeOffset + payload.length;

    // Periodically compact back to OPFS_HEADER_REGION_BYTES on even commits
    // once the alternate slot is safely durable.
    if (writeOffset > 256 * 1024) {
      writeAll(this.handle, OPFS_HEADER_REGION_BYTES, payload);
      this.handle.flush();
      const compacted: SlotMeta = {
        seq: nextSeq + 1,
        offset: OPFS_HEADER_REGION_BYTES,
        length: payload.length,
        crc: payloadCrc,
      };
      const altSlot: 0 | 1 = nextSlot === 0 ? 1 : 0;
      writeAll(this.handle, altSlot * OPFS_SLOT_HEADER_BYTES, encodeSlot(compacted));
      this.handle.truncate(OPFS_HEADER_REGION_BYTES + payload.length);
      this.handle.flush();
      this.activeSeq = compacted.seq;
      this.activeSlot = altSlot;
      this.activeEnd = OPFS_HEADER_REGION_BYTES + payload.length;
    }
  }

  getUtf8(table: string, key: string): string | undefined {
    return this.tables.get(table)?.get(key);
  }

  putUtf8(table: string, key: string, value: string): void {
    let map = this.tables.get(table);
    if (!map) {
      map = new Map<string, string>();
      this.tables.set(table, map);
    }
    map.set(key, value);
    this.commitSnapshot();
  }

  del(table: string, key: string): void {
    const map = this.tables.get(table);
    if (!map || !map.has(key)) return;
    map.delete(key);
    this.commitSnapshot();
  }

  list(table: string): string[] {
    const map = this.tables.get(table);
    if (!map) return [];
    return Array.from(map.keys()).sort();
  }

  close(): void {
    this.handle.close();
  }
}

/**
 * Non-destructively imports records from an existing `.acop` fallback store into a
 * freshly created `WasmRedbEngine` (`autocompare-store.redb`) so upgrading from Vite
 * dev/preview to a staged Wasm build preserves saved sessions, settings, and UI prefs.
 */
async function seedFreshWasmRedbFromFallbackIfPresent(
  root: OpfsDirectoryLike,
  target: WasmRedbEngine,
): Promise<number> {
  let fallbackFileHandle: OpfsFileHandleLike;
  try {
    fallbackFileHandle = await root.getFileHandle(OPFS_JS_FALLBACK_FILENAME, { create: false });
  } catch {
    return 0;
  }

  const fallbackSync = await fallbackFileHandle.createSyncAccessHandle();
  if (fallbackSync.getSize() === 0) {
    fallbackSync.close();
    return 0;
  }

  let imported = 0;
  let source: OpfsSyncHandleEngine | null = null;
  try {
    source = new OpfsSyncHandleEngine(fallbackSync);
    for (const table of MIGRATABLE_TABLES) {
      const keys = source.list(table);
      for (const key of keys) {
        if (target.getUtf8(table, key) !== undefined) continue;
        const val = source.getUtf8(table, key);
        if (val !== undefined) {
          target.putUtf8(table, key, val);
          imported += 1;
        }
      }
    }
  } finally {
    if (source !== null) {
      source.close();
    } else {
      fallbackSync.close();
    }
  }
  return imported;
}

/**
 * Opens the appropriate OPFS storage engine with strict file isolation:
 * - If `wasmFactory` is available (`!== null`), opens `OPFS_WASM_REDB_FILENAME`
 *   (`autocompare-store.redb`), validates its `redb` magic header, and binds `WasmRedbEngine`.
 *   Any error during `redb` open propagates immediately (never silently falling back or overwriting).
 * - If `wasmFactory` is `null` (Wasm bundle not staged), opens `OPFS_JS_FALLBACK_FILENAME`
 *   (`autocompare-store.acop`) and binds `OpfsSyncHandleEngine` with strict `ACOP` verification.
 */
export async function openOpfsWorkerEngine(
  root: OpfsDirectoryLike,
  wasmFactory: WasmStoreBoundFactory | null,
): Promise<OpfsKvEngine> {
  if (wasmFactory !== null) {
    const redbFileHandle = await root.getFileHandle(OPFS_WASM_REDB_FILENAME, { create: true });
    if (typeof redbFileHandle.createSyncAccessHandle !== "function") {
      throw new Error("FileSystemFileHandle.createSyncAccessHandle() is unavailable");
    }
    const redbSync = await redbFileHandle.createSyncAccessHandle();
    const wasFreshRedb = redbSync.getSize() === 0;
    try {
      assertWasmRedbHeaderOrEmpty(redbSync);
      const bindings = await wasmFactory(redbSync);
      const engine = new WasmRedbEngine(bindings, redbSync);
      if (wasFreshRedb) {
        await seedFreshWasmRedbFromFallbackIfPresent(root, engine);
      }
      return engine;
    } catch (err) {
      redbSync.close();
      throw err;
    }
  }

  const acopFileHandle = await root.getFileHandle(OPFS_JS_FALLBACK_FILENAME, { create: true });
  if (typeof acopFileHandle.createSyncAccessHandle !== "function") {
    throw new Error("FileSystemFileHandle.createSyncAccessHandle() is unavailable");
  }
  const acopSync = await acopFileHandle.createSyncAccessHandle();
  try {
    return new OpfsSyncHandleEngine(acopSync);
  } catch (err) {
    acopSync.close();
    throw err;
  }
}

// ---------------------------------------------------------------------------
// Storage IPC command dispatcher (`store_*`, `session_*`, `settings_*`)
// ---------------------------------------------------------------------------

const STORAGE_COMMANDS = new Set<string>([
  "opfs_ping",
  "store_get",
  "store_put",
  "store_del",
  "store_list",
  "session_list",
  "session_load",
  "session_save",
  "session_delete",
  "settings_get",
  "settings_set",
]);

export function isStorageIpcCommand(cmd: string): boolean {
  return STORAGE_COMMANDS.has(cmd);
}

const DEFAULT_SETTINGS: AppSettings = {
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

function normalizeScope(raw: unknown): "ui_prefs" | "ephemeral" {
  const s = typeof raw === "string" ? raw.trim() : "";
  if (s === "ui_prefs" || s === "prefs" || s === "local") return "ui_prefs";
  if (s === "ephemeral" || s === "session") return "ephemeral";
  throw new Error(`unsupported kv scope '${String(raw)}'; expected 'ui_prefs' or 'ephemeral'`);
}

function validateKey(raw: unknown): string {
  if (typeof raw !== "string" || raw.length === 0 || raw.includes("\0")) {
    throw new Error("store key must be a non-empty string without NUL bytes");
  }
  return raw;
}

function validateSessionId(raw: unknown): string {
  if (
    typeof raw !== "string" ||
    raw.length === 0 ||
    raw.length > 128 ||
    raw === "." ||
    raw === ".." ||
    raw.includes("/") ||
    raw.includes("\\") ||
    raw.includes("\0")
  ) {
    throw new Error(`invalid session id '${String(raw)}'`);
  }
  return raw;
}

export class OpfsWorkerHost {
  private readonly engine: OpfsKvEngine;
  private sessionSeq = 1;

  constructor(engine: OpfsKvEngine) {
    this.engine = engine;
  }

  get engineKind(): OpfsEngineKind {
    return this.engine.engineKind;
  }

  close(): void {
    this.engine.close();
  }

  handle(req: OpfsWorkerRequest): OpfsWorkerResponse {
    try {
      const result = this.dispatch(req.cmd, req.args ?? {});
      return { id: req.id, ok: true, result };
    } catch (err) {
      return {
        id: req.id,
        ok: false,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  }

  private dispatch(cmd: string, args: Record<string, unknown>): unknown {
    switch (cmd) {
      case "opfs_ping":
        return { status: "ok", engine: this.engine.engineKind };

      case "store_get": {
        const scope = normalizeScope(args["scope"]);
        const key = validateKey(args["key"]);
        return this.engine.getUtf8(scope, key) ?? null;
      }

      case "store_put": {
        const scope = normalizeScope(args["scope"]);
        const key = validateKey(args["key"]);
        const value = typeof args["value"] === "string" ? args["value"] : "";
        this.engine.putUtf8(scope, key, value);
        return null;
      }

      case "store_del": {
        const scope = normalizeScope(args["scope"]);
        const key = validateKey(args["key"]);
        this.engine.del(scope, key);
        return null;
      }

      case "store_list": {
        const scope = normalizeScope(args["scope"]);
        return this.engine.list(scope);
      }

      case "session_list": {
        const ids = this.engine.list("sessions");
        const entries: SessionEntry[] = [];
        for (const id of ids) {
          const raw = this.engine.getUtf8("sessions", id);
          if (!raw) continue;
          try {
            const doc = JSON.parse(raw) as SessionDocument;
            entries.push({
              id,
              name: typeof doc.name === "string" && doc.name.length > 0 ? doc.name : id,
              tabs: Array.isArray(doc.tabs) ? doc.tabs.length : 0,
              locked: doc.locked === true,
            });
          } catch {
            // Skip malformed records
          }
        }
        return entries;
      }

      case "session_load": {
        const id = validateSessionId(args["id"]);
        const raw = this.engine.getUtf8("sessions", id);
        if (raw === undefined) {
          throw new Error(`session '${id}' not found`);
        }
        return JSON.parse(raw) as SessionDocument;
      }

      case "session_save": {
        const rawDesc = args["descriptor"];
        if (!rawDesc || typeof rawDesc !== "object" || Array.isArray(rawDesc)) {
          throw new Error("missing object parameter 'descriptor'");
        }
        const doc = rawDesc as SessionDocument;
        if (doc.locked) {
          throw new Error("cannot save a locked session descriptor");
        }
        const id = `sess-opfs-${Date.now()}-${this.sessionSeq}`;
        this.sessionSeq += 1;
        this.engine.putUtf8("sessions", id, JSON.stringify(doc));
        return id;
      }

      case "session_delete": {
        const id = validateSessionId(args["id"]);
        const existingRaw = this.engine.getUtf8("sessions", id);
        if (existingRaw === undefined) return false;
        const existing = JSON.parse(existingRaw) as SessionDocument;
        if (existing.locked) {
          throw new Error(`session '${id}' is locked against deletion`);
        }
        this.engine.del("sessions", id);
        return true;
      }

      case "settings_get": {
        const raw = this.engine.getUtf8("settings", "app_settings");
        if (!raw) return { ...DEFAULT_SETTINGS };
        return { ...DEFAULT_SETTINGS, ...(JSON.parse(raw) as Partial<AppSettings>) };
      }

      case "settings_set": {
        const patch = args["patch"];
        if (!patch || typeof patch !== "object" || Array.isArray(patch)) {
          throw new Error("missing object parameter 'patch'");
        }
        const curRaw = this.engine.getUtf8("settings", "app_settings");
        const cur: AppSettings = curRaw
          ? { ...DEFAULT_SETTINGS, ...(JSON.parse(curRaw) as Partial<AppSettings>) }
          : { ...DEFAULT_SETTINGS };
        if (cur.locked) {
          throw new Error("settings are locked against modification");
        }
        const p = patch as Record<string, unknown>;
        const next: AppSettings = {
          ...cur,
          ...(typeof p["theme"] === "string" ? { theme: p["theme"] } : {}),
          ...(typeof p["keymap"] === "string" ? { keymap: p["keymap"] } : {}),
          ...(typeof p["grammar_preset_name"] === "string"
            ? { grammar_preset_name: p["grammar_preset_name"] }
            : {}),
          ...(Array.isArray(p["grammar_presets"])
            ? { grammar_presets: p["grammar_presets"] as AppSettings["grammar_presets"] }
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
        this.engine.putUtf8("settings", "app_settings", JSON.stringify(next));
        return next;
      }

      default:
        throw new Error(`unsupported OPFS worker command '${cmd}'`);
    }
  }
}
