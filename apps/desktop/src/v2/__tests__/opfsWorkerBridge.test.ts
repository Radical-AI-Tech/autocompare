import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { comparatorList, comparatorRun } from "../../ipc/comparators.ts";
import { mockInvoke } from "../../ipc/mockAdapter.ts";
import {
  __setBrowserOpfsBridgeForTests,
  createOpfsBridgeClient,
  getBrowserOpfsBridge,
  type MessageEndpointLike,
} from "../../ipc/opfsBridge.ts";
import {
  OPFS_JS_FALLBACK_FILENAME,
  OPFS_WASM_REDB_FILENAME,
  OpfsFormatMismatchError,
  OpfsSyncHandleEngine,
  OpfsWorkerHost,
  openOpfsWorkerEngine,
  REDB_MAGIC_BYTES,
  WasmRedbEngine,
  type OpfsDirectoryLike,
  type OpfsFileHandleLike,
  type OpfsWorkerRequest,
  type OpfsWorkerResponse,
  type SyncAccessHandleLike,
  type WasmOpfsStoreBindings,
} from "../../ipc/opfsWorkerCore.ts";
import type { AppSettings, SessionDocument, SessionEntry } from "../../ipc/session.ts";

/** In-memory W3C `FileSystemSyncAccessHandle` simulator over a resizable byte buffer. */
class MemorySyncAccessHandle implements SyncAccessHandleLike {
  private buf = new Uint8Array(0);
  closed = false;
  flushes = 0;
  writes = 0;

  constructor(initial?: Uint8Array) {
    if (initial) {
      this.buf = new Uint8Array(initial);
    }
  }

  snapshotBytes(): Uint8Array {
    return new Uint8Array(this.buf);
  }

  corruptRange(offset: number, bytes: readonly number[]): void {
    for (let i = 0; i < bytes.length; i += 1) {
      if (offset + i < this.buf.length) {
        this.buf[offset + i] = bytes[i] ?? 0;
      }
    }
  }

  getSize(): number {
    return this.buf.length;
  }

  read(target: Uint8Array, options?: { at?: number }): number {
    const at = options?.at ?? 0;
    if (at >= this.buf.length) return 0;
    const avail = Math.min(target.length, this.buf.length - at);
    target.set(this.buf.subarray(at, at + avail), 0);
    return avail;
  }

  write(source: Uint8Array, options?: { at?: number }): number {
    this.writes += 1;
    const at = options?.at ?? 0;
    const end = at + source.length;
    if (end > this.buf.length) {
      const grown = new Uint8Array(end);
      grown.set(this.buf, 0);
      this.buf = grown;
    }
    this.buf.set(source, at);
    return source.length;
  }

  truncate(newSize: number): void {
    this.writes += 1;
    if (newSize < this.buf.length) {
      this.buf = this.buf.slice(0, newSize);
    } else if (newSize > this.buf.length) {
      const grown = new Uint8Array(newSize);
      grown.set(this.buf, 0);
      this.buf = grown;
    }
  }

  flush(): void {
    this.flushes += 1;
  }

  close(): void {
    this.closed = true;
  }
}

/** In-memory OPFS directory simulator supporting multiple named files. */
class MemoryOpfsDirectory implements OpfsDirectoryLike {
  readonly files = new Map<string, Uint8Array>();
  readonly openedHandles: Array<{ readonly name: string; readonly handle: MemorySyncAccessHandle }> = [];

  async getFileHandle(
    name: string,
    options?: { create?: boolean },
  ): Promise<OpfsFileHandleLike> {
    if (!this.files.has(name)) {
      if (!options?.create) {
        throw new Error(`NotFoundError: '${name}' does not exist`);
      }
      this.files.set(name, new Uint8Array(0));
    }
    return {
      createSyncAccessHandle: async () => {
        const backing = new MemorySyncAccessHandle(this.files.get(name));
        const origWrite = backing.write.bind(backing);
        const origTruncate = backing.truncate.bind(backing);
        backing.write = (src, opts) => {
          const n = origWrite(src, opts);
          this.files.set(name, backing.snapshotBytes());
          return n;
        };
        backing.truncate = (sz) => {
          origTruncate(sz);
          this.files.set(name, backing.snapshotBytes());
        };
        this.openedHandles.push({ name, handle: backing });
        return backing;
      },
    };
  }
}

function createFakeWasmStore(handle: SyncAccessHandleLike): {
  bindings: WasmOpfsStoreBindings;
  tables: Map<string, Map<string, string>>;
} {
  if (handle.getSize() === 0) {
    const header = new Uint8Array(64);
    header.set(REDB_MAGIC_BYTES, 0);
    handle.write(header, { at: 0 });
    handle.flush();
  }
  const tables = new Map<string, Map<string, string>>();
  const bindings: WasmOpfsStoreBindings = {
    getUtf8(table, key) {
      return tables.get(table)?.get(key);
    },
    putUtf8(table, key, value) {
      let m = tables.get(table);
      if (!m) {
        m = new Map();
        tables.set(table, m);
      }
      m.set(key, value);
    },
    del(table, key) {
      tables.get(table)?.delete(key);
    },
    list(table) {
      return Array.from(tables.get(table)?.keys() ?? []).sort();
    },
  };
  return { bindings, tables };
}

/** Connects `createOpfsBridgeClient` to an `OpfsWorkerHost` via async microtask message passing. */
function connectBridgeToHost(host: OpfsWorkerHost) {
  const listeners: Array<(ev: { readonly data: OpfsWorkerResponse }) => void> = [];
  const endpoint: MessageEndpointLike = {
    postMessage(req: OpfsWorkerRequest): void {
      queueMicrotask(() => {
        const resp = host.handle(req);
        for (const fn of listeners) {
          fn({ data: resp });
        }
      });
    },
    addEventListener(_type, listener): void {
      listeners.push(listener);
    },
    terminate(): void {
      host.close();
    },
  };
  return createOpfsBridgeClient(endpoint, 2000);
}

describe("Task 2 — ComparatorPlugin frontend IPC client & mock parity", () => {
  it("lists all 6 built-in comparator descriptors and auto-infers comparators by path", async () => {
    const descriptors = await comparatorList(mockInvoke);
    assert.equal(descriptors.length, 6);
    assert.deepEqual(
      descriptors.map((d) => d.id),
      ["text", "folder", "table", "hex", "picture", "audio"],
    );

    const csvSummary = await comparatorRun(
      { leftPath: "/tmp/left.csv", rightPath: "/tmp/right.csv" },
      mockInvoke,
    );
    assert.equal(csvSummary.comparatorId, "table");
    assert.equal(csvSummary.verdict, "different");

    const sameSummary = await comparatorRun(
      {
        comparatorId: "picture",
        leftPath: "/tmp/logo.png",
        rightPath: "/tmp/logo.png",
      },
      mockInvoke,
    );
    assert.equal(sameSummary.comparatorId, "picture");
    assert.equal(sameSummary.verdict, "identical");
    assert.equal(sameSummary.diffCount, 0);
  });
});

describe("Task 3 — Dedicated Web Worker Wasm OPFS Bridge", () => {
  it("delegates store_*, session_*, and settings_* to WasmOpfsStore bindings (wasm-redb engine)", async () => {
    const tables = new Map<string, Map<string, string>>();
    let freed = false;
    const fakeWasmStore: WasmOpfsStoreBindings = {
      getUtf8(table, key) {
        return tables.get(table)?.get(key);
      },
      putUtf8(table, key, value) {
        let m = tables.get(table);
        if (!m) {
          m = new Map();
          tables.set(table, m);
        }
        m.set(key, value);
      },
      del(table, key) {
        tables.get(table)?.delete(key);
      },
      list(table) {
        return Array.from(tables.get(table)?.keys() ?? []).sort();
      },
      free() {
        freed = true;
      },
    };

    const syncHandle = new MemorySyncAccessHandle();
    const host = new OpfsWorkerHost(new WasmRedbEngine(fakeWasmStore, syncHandle));
    const bridge = connectBridgeToHost(host);

    const ping = await bridge.ping();
    assert.deepEqual(ping, { status: "ok", engine: "wasm-redb" });

    await bridge.invoke("store_put", {
      scope: "ui_prefs",
      key: "v2.keymap",
      value: "vim",
    });
    assert.equal(
      await bridge.invoke<string | null>("store_get", {
        scope: "ui_prefs",
        key: "v2.keymap",
      }),
      "vim",
    );

    const doc: SessionDocument = {
      schema_version: 1,
      name: "OPFS Workspace",
      locked: false,
      active_tab_index: 0,
      tabs: [
        {
          id: "t1",
          title: "Cargo.toml diff",
          session_type: "text",
          left_path: "/a/Cargo.toml",
          right_path: "/b/Cargo.toml",
          base_path: null,
          output_path: null,
          read_only: false,
          locked: false,
          options: {},
        },
      ],
    };
    const savedId = await bridge.invoke<string>("session_save", { descriptor: doc });
    const listed = await bridge.invoke<SessionEntry[]>("session_list", {});
    assert.equal(listed.length, 1);
    assert.equal(listed[0]?.name, "OPFS Workspace");

    const updatedSettings = await bridge.invoke<AppSettings>("settings_set", {
      patch: { theme: "light", tab_size: 2 },
    });
    assert.equal(updatedSettings.theme, "light");
    assert.equal(updatedSettings.tab_size, 2);

    assert.equal(await bridge.invoke<boolean>("session_delete", { id: savedId }), true);
    bridge.dispose();
    assert.equal(freed, true);
    assert.equal(syncHandle.closed, true);
  });

  it("persists across OPFS SyncAccessHandle worker restarts and recovers from a torn superblock/payload write", async () => {
    const handle1 = new MemorySyncAccessHandle();
    const host1 = new OpfsWorkerHost(new OpfsSyncHandleEngine(handle1));
    const bridge1 = connectBridgeToHost(host1);

    await bridge1.invoke("store_put", {
      scope: "ui_prefs",
      key: "theme",
      value: "dark",
    });
    await bridge1.invoke("store_put", {
      scope: "ui_prefs",
      key: "sidebarWidth",
      value: "310",
    });
    assert.ok(handle1.flushes >= 4);
    const diskSnapshot = handle1.snapshotBytes();
    bridge1.dispose();

    // Simulate reopening in a fresh Dedicated Worker instance over the persisted OPFS file
    const handle2 = new MemorySyncAccessHandle(diskSnapshot);
    const host2 = new OpfsWorkerHost(new OpfsSyncHandleEngine(handle2));
    const bridge2 = connectBridgeToHost(host2);
    assert.equal(
      await bridge2.invoke<string | null>("store_get", {
        scope: "ui_prefs",
        key: "sidebarWidth",
      }),
      "310",
    );
    bridge2.dispose();

    // Corrupt slot 1 header (bytes 24..48) to simulate a torn commit on the latest write;
    // engine must cleanly fall back to the intact previous slot ("theme" === "dark").
    const tornHandle = new MemorySyncAccessHandle(diskSnapshot);
    tornHandle.corruptRange(24, [0xff, 0x00, 0xaa, 0x55]);
    const recoveredHost = new OpfsWorkerHost(new OpfsSyncHandleEngine(tornHandle));
    const recoveredBridge = connectBridgeToHost(recoveredHost);
    assert.equal(
      await recoveredBridge.invoke<string | null>("store_get", {
        scope: "ui_prefs",
        key: "theme",
      }),
      "dark",
    );
    recoveredBridge.dispose();
  });

  it("isolates autocompare-store.redb vs autocompare-store.acop and migrates sessions/settings/prefs on Wasm upgrade", async () => {
    const opfsDir = new MemoryOpfsDirectory();

    // 1. Run without staged Wasm: writes exclusively to autocompare-store.acop
    const fallbackEngine = await openOpfsWorkerEngine(opfsDir, null);
    assert.equal(fallbackEngine.engineKind, "opfs-sync-handle");
    assert.equal(opfsDir.files.has(OPFS_WASM_REDB_FILENAME), false);
    assert.equal(opfsDir.files.has(OPFS_JS_FALLBACK_FILENAME), true);

    const fallbackHost = new OpfsWorkerHost(fallbackEngine);
    const fallbackBridge = connectBridgeToHost(fallbackHost);
    await fallbackBridge.invoke("store_put", {
      scope: "ui_prefs",
      key: "v2.theme",
      value: "solarized",
    });
    const savedSessionId = await fallbackBridge.invoke<string>("session_save", {
      descriptor: {
        schema_version: 1,
        name: "Dev Fallback Session",
        locked: false,
        active_tab_index: 0,
        tabs: [],
      },
    });
    await fallbackBridge.invoke("settings_set", {
      patch: { keymap: "vim", tab_size: 2 },
    });
    fallbackBridge.dispose();

    const acopBytesBeforeUpgrade = new Uint8Array(
      opfsDir.files.get(OPFS_JS_FALLBACK_FILENAME) ?? [],
    );
    assert.ok(acopBytesBeforeUpgrade.length >= 64);

    // 2. Upgrade to staged Wasm: opens autocompare-store.redb and seeds from .acop without mutating .acop
    const wasmEngine = await openOpfsWorkerEngine(opfsDir, (h) => createFakeWasmStore(h).bindings);
    assert.equal(wasmEngine.engineKind, "wasm-redb");
    assert.equal(opfsDir.files.has(OPFS_WASM_REDB_FILENAME), true);
    assert.deepEqual(opfsDir.files.get(OPFS_JS_FALLBACK_FILENAME), acopBytesBeforeUpgrade);

    const wasmHost = new OpfsWorkerHost(wasmEngine);
    const wasmBridge = connectBridgeToHost(wasmHost);
    assert.equal(
      await wasmBridge.invoke<string | null>("store_get", {
        scope: "ui_prefs",
        key: "v2.theme",
      }),
      "solarized",
    );
    const migratedSessions = await wasmBridge.invoke<SessionEntry[]>("session_list", {});
    assert.equal(migratedSessions.length, 1);
    assert.equal(migratedSessions[0]?.id, savedSessionId);
    assert.equal(migratedSessions[0]?.name, "Dev Fallback Session");
    const migratedSettings = await wasmBridge.invoke<AppSettings>("settings_get", {});
    assert.equal(migratedSettings.keymap, "vim");
    assert.equal(migratedSettings.tab_size, 2);
    wasmBridge.dispose();

    // 3. Subsequent fallback run (e.g. local Vite dev without Wasm) leaves autocompare-store.redb untouched
    const redbSnapshot = new Uint8Array(opfsDir.files.get(OPFS_WASM_REDB_FILENAME) ?? []);
    const fallbackAgain = await openOpfsWorkerEngine(opfsDir, null);
    fallbackAgain.putUtf8("ui_prefs", "devOnlyKey", "1");
    fallbackAgain.close();
    assert.deepEqual(opfsDir.files.get(OPFS_WASM_REDB_FILENAME), redbSnapshot);
  });

  it("hard-errors with OpfsFormatMismatchError on redb/ACOP magic mismatch or dual-slot corruption without overwriting", async () => {
    // 1. OpfsSyncHandleEngine pointed at an upstream redb file must refuse and write 0 bytes
    const redbBytes = new Uint8Array(512);
    redbBytes.set(REDB_MAGIC_BYTES, 0);
    redbBytes.fill(0xab, REDB_MAGIC_BYTES.length);
    const redbHandle = new MemorySyncAccessHandle(redbBytes);

    assert.throws(
      () => new OpfsSyncHandleEngine(redbHandle),
      (err: unknown) =>
        err instanceof OpfsFormatMismatchError &&
        err.message.includes("upstream redb database header"),
    );
    assert.equal(redbHandle.writes, 0);
    assert.deepEqual(redbHandle.snapshotBytes(), redbBytes);

    // 2. WasmRedbEngine / openOpfsWorkerEngine pointed at an ACOP file must refuse and close handle
    const acopSeed = new MemorySyncAccessHandle();
    const acopWriter = new OpfsSyncHandleEngine(acopSeed);
    acopWriter.putUtf8("sessions", "s1", '{"schema_version":1,"name":"KeepMe","tabs":[]}');
    const acopBytes = acopSeed.snapshotBytes();
    acopWriter.close();

    const opfsDirWithForeignRedb = new MemoryOpfsDirectory();
    opfsDirWithForeignRedb.files.set(OPFS_WASM_REDB_FILENAME, new Uint8Array(acopBytes));
    await assert.rejects(
      () =>
        openOpfsWorkerEngine(
          opfsDirWithForeignRedb,
          (h) => createFakeWasmStore(h).bindings,
        ),
      (err: unknown) =>
        err instanceof OpfsFormatMismatchError &&
        err.message.includes("upstream redb magic header"),
    );
    assert.deepEqual(opfsDirWithForeignRedb.files.get(OPFS_WASM_REDB_FILENAME), acopBytes);
    assert.equal(opfsDirWithForeignRedb.openedHandles[0]?.handle.closed, true);

    // 3. Truncated non-empty header (< 64 bytes) and foreign >= 64-byte file both hard-error
    const shortForeign = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    const shortHandle = new MemorySyncAccessHandle(shortForeign);
    assert.throws(() => new OpfsSyncHandleEngine(shortHandle), OpfsFormatMismatchError);
    assert.equal(shortHandle.writes, 0);

    const garbage64 = new Uint8Array(128).fill(0x7e);
    const garbageHandle = new MemorySyncAccessHandle(garbage64);
    assert.throws(() => new OpfsSyncHandleEngine(garbageHandle), OpfsFormatMismatchError);
    assert.equal(garbageHandle.writes, 0);

    // 4. Dual-slot payload corruption must hard-error instead of starting empty and wiping sessions
    const dualHandle = new MemorySyncAccessHandle();
    const dualEngine = new OpfsSyncHandleEngine(dualHandle);
    dualEngine.putUtf8("sessions", "s1", '{"name":"V1"}');
    dualEngine.putUtf8("sessions", "s2", '{"name":"V2"}');
    const validDualBytes = dualHandle.snapshotBytes();
    dualEngine.close();

    const bothPayloadsCorrupt = new MemorySyncAccessHandle(validDualBytes);
    for (let i = 64; i < bothPayloadsCorrupt.getSize(); i += 1) {
      bothPayloadsCorrupt.corruptRange(i, [0xff]);
    }
    const writesBeforeOpen = bothPayloadsCorrupt.writes;
    assert.throws(
      () => new OpfsSyncHandleEngine(bothPayloadsCorrupt),
      (err: unknown) =>
        err instanceof OpfsFormatMismatchError &&
        err.message.includes("all ACOP superblock slots failed"),
    );
    assert.equal(bothPayloadsCorrupt.writes, writesBeforeOpen);
  });

  it("executes real compiled WasmOpfsStore redb MVCC B+tree over SyncAccessHandle when public/wasm bundle is staged", async () => {
    const here = path.dirname(fileURLToPath(import.meta.url));
    const stagedJsPath = path.resolve(here, "../../../public/wasm/autocompare_store_redb.js");
    const stagedWasmPath = path.resolve(here, "../../../public/wasm/autocompare_store_redb_bg.wasm");
    if (!fs.existsSync(stagedJsPath) || !fs.existsSync(stagedWasmPath)) {
      return;
    }

    const wasmBytes = fs.readFileSync(stagedWasmPath);
    assert.ok(wasmBytes.byteLength > 10_000, "compiled redb .wasm binary must be non-trivial");

    const wasmMod = (await import(pathToFileURL(stagedJsPath).href)) as {
      default?: (input?: unknown) => Promise<unknown>;
      initSync?: (input: unknown) => unknown;
      WasmOpfsStore: {
        new (handle: SyncAccessHandleLike): WasmOpfsStoreBindings;
        openInMemory(): WasmOpfsStoreBindings;
      };
    };
    if (typeof wasmMod.initSync === "function") {
      wasmMod.initSync({ module: wasmBytes });
    } else if (typeof wasmMod.default === "function") {
      await wasmMod.default({ module_or_path: wasmBytes });
    }

    const memStore = wasmMod.WasmOpfsStore.openInMemory();
    memStore.putUtf8("ui_prefs", "probe", "ok");
    assert.equal(memStore.getUtf8("ui_prefs", "probe"), "ok");
    memStore.free?.();

    const opfsDir = new MemoryOpfsDirectory();
    const engine1 = await openOpfsWorkerEngine(
      opfsDir,
      (handle) => new wasmMod.WasmOpfsStore(handle),
    );
    assert.equal(engine1.engineKind, "wasm-redb");
    const host1 = new OpfsWorkerHost(engine1);
    const bridge1 = connectBridgeToHost(host1);

    await bridge1.invoke("store_put", {
      scope: "ui_prefs",
      key: "v2.wasm.verified",
      value: "true",
    });
    const savedId = await bridge1.invoke<string>("session_save", {
      descriptor: {
        schema_version: 1,
        name: "Real Wasm redb OPFS Session",
        locked: false,
        active_tab_index: 0,
        tabs: [],
      },
    });
    bridge1.dispose();

    const persistedRedb = opfsDir.files.get(OPFS_WASM_REDB_FILENAME);
    assert.ok(persistedRedb && persistedRedb.byteLength >= 4096);
    assert.deepEqual(persistedRedb.subarray(0, REDB_MAGIC_BYTES.length), REDB_MAGIC_BYTES);

    const engine2 = await openOpfsWorkerEngine(
      opfsDir,
      (handle) => new wasmMod.WasmOpfsStore(handle),
    );
    const host2 = new OpfsWorkerHost(engine2);
    const bridge2 = connectBridgeToHost(host2);
    assert.equal(
      await bridge2.invoke<string | null>("store_get", {
        scope: "ui_prefs",
        key: "v2.wasm.verified",
      }),
      "true",
    );
    const sessions = await bridge2.invoke<SessionEntry[]>("session_list", {});
    assert.equal(sessions.length, 1);
    assert.equal(sessions[0]?.id, savedId);
    assert.equal(sessions[0]?.name, "Real Wasm redb OPFS Session");
    bridge2.dispose();
  });

  it("disposes client and terminates worker when opfs_ping fails in getBrowserOpfsBridge", async () => {
    const prevWindowDesc = Object.getOwnPropertyDescriptor(globalThis, "window");
    const prevNavigatorDesc = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    const prevWorkerDesc = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    let terminated = false;

    class FailingPingWorker {
      private readonly messageListeners: Array<(ev: { readonly data?: OpfsWorkerResponse }) => void> = [];

      addEventListener(
        type: "message" | "error",
        listener: (ev: { readonly data?: OpfsWorkerResponse }) => void,
      ): void {
        if (type === "message") {
          this.messageListeners.push(listener);
        }
      }

      postMessage(req: OpfsWorkerRequest): void {
        queueMicrotask(() => {
          for (const fn of this.messageListeners) {
            fn({ data: { id: req.id, ok: false, error: "ping failed" } });
          }
        });
      }

      terminate(): void {
        terminated = true;
      }
    }

    Object.defineProperty(globalThis, "window", {
      value: {},
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, "navigator", {
      value: { storage: { getDirectory: async () => ({}) } },
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, "Worker", {
      value: FailingPingWorker,
      configurable: true,
      writable: true,
    });

    __setBrowserOpfsBridgeForTests(null);
    try {
      const bridge = await getBrowserOpfsBridge();
      assert.equal(bridge, null);
      assert.equal(terminated, true);
    } finally {
      __setBrowserOpfsBridgeForTests(null);
      if (prevWindowDesc) Object.defineProperty(globalThis, "window", prevWindowDesc);
      else delete (globalThis as Record<string, unknown>).window;
      if (prevNavigatorDesc) Object.defineProperty(globalThis, "navigator", prevNavigatorDesc);
      else delete (globalThis as Record<string, unknown>).navigator;
      if (prevWorkerDesc) Object.defineProperty(globalThis, "Worker", prevWorkerDesc);
      else delete (globalThis as Record<string, unknown>).Worker;
    }
  });
});
