/**
 * Dedicated Web Worker entrypoint acquiring a W3C OPFS `FileSystemSyncAccessHandle`
 * with strict per-format file isolation:
 * - `WasmOpfsStore` (`crates/store-redb` Wasm build staged via `cargo run -p xtask -- wasm-bindgen`)
 *   exclusively opens `autocompare-store.redb`.
 * - `OpfsSyncHandleEngine` (when prebuilt `.wasm` assets are not staged in `public/wasm/`)
 *   exclusively opens `autocompare-store.acop`.
 * - Format/magic mismatches or database corruption hard-error instead of silently overwriting.
 */

import {
  openOpfsWorkerEngine,
  OpfsWorkerHost,
  type OpfsDirectoryLike,
  type OpfsWorkerRequest,
  type SyncAccessHandleLike,
  type WasmOpfsStoreBindings,
  type WasmStoreBoundFactory,
} from "./opfsWorkerCore.ts";

interface WasmRedbModule {
  default?: (moduleOrPath?: string | URL) => Promise<unknown>;
  WasmOpfsStore?: new (handle: SyncAccessHandleLike) => WasmOpfsStoreBindings;
}

const DEFAULT_STAGED_WASM_JS = "/wasm/autocompare_store_redb.js";
const DEFAULT_STAGED_WASM_BG = "/wasm/autocompare_store_redb_bg.wasm";

let hostPromise: Promise<OpfsWorkerHost> | null = null;

function resolveDefaultStagedWasmUrls(): { jsUrl: string; bgUrl: string } {
  const href =
    typeof self !== "undefined" && typeof self.location?.href === "string"
      ? self.location.href
      : "";
  if (href.includes("/assets/")) {
    return {
      jsUrl: new URL("../wasm/autocompare_store_redb.js", href).href,
      bgUrl: new URL("../wasm/autocompare_store_redb_bg.wasm", href).href,
    };
  }
  return {
    jsUrl: DEFAULT_STAGED_WASM_JS,
    bgUrl: DEFAULT_STAGED_WASM_BG,
  };
}

/**
 * Probes whether the `WasmOpfsStore` JS/Wasm bundle is available before touching
 * any OPFS file handle. Any runtime error raised later when opening the database
 * handle propagates directly instead of falling back to an empty store.
 */
async function probeWasmStoreFactory(): Promise<WasmStoreBoundFactory | null> {
  const g = globalThis as unknown as {
    __AUTOCOMPARE_WASM_STORE_FACTORY__?: WasmStoreBoundFactory;
  };
  if (typeof g.__AUTOCOMPARE_WASM_STORE_FACTORY__ === "function") {
    return g.__AUTOCOMPARE_WASM_STORE_FACTORY__;
  }

  const defaults = resolveDefaultStagedWasmUrls();
  const configuredJs = (import.meta.env?.VITE_STORE_REDB_WASM_JS as string | undefined)?.trim();
  const isDefaultJs = !configuredJs || configuredJs.length === 0;
  const wasmJsUrl = isDefaultJs ? defaults.jsUrl : configuredJs;

  try {
    const mod = (await import(/* @vite-ignore */ wasmJsUrl)) as WasmRedbModule;
    if (typeof mod.default === "function") {
      if (isDefaultJs) {
        await mod.default(defaults.bgUrl);
      } else {
        await mod.default();
      }
    }
    if (typeof mod.WasmOpfsStore === "function") {
      const Ctor = mod.WasmOpfsStore;
      return (handle: SyncAccessHandleLike) => new Ctor(handle);
    }
  } catch {
    // Module asset is not staged in public/wasm/ -> use isolated autocompare-store.acop fallback
  }
  return null;
}

async function initWorkerHost(): Promise<OpfsWorkerHost> {
  if (!navigator?.storage || typeof navigator.storage.getDirectory !== "function") {
    throw new Error("OPFS navigator.storage.getDirectory() is unavailable in this worker");
  }
  const root = (await navigator.storage.getDirectory()) as unknown as OpfsDirectoryLike;
  const wasmFactory = await probeWasmStoreFactory();
  const engine = await openOpfsWorkerEngine(root, wasmFactory);
  return new OpfsWorkerHost(engine);
}

function getHost(): Promise<OpfsWorkerHost> {
  if (hostPromise === null) {
    hostPromise = initWorkerHost().catch((err) => {
      hostPromise = null;
      throw err;
    });
  }
  return hostPromise;
}

// Serialize all OPFS commands sequentially inside the Dedicated Worker
let queue: Promise<void> = Promise.resolve();

if (typeof self !== "undefined" && typeof self.addEventListener === "function") {
  self.addEventListener("message", (ev: MessageEvent<OpfsWorkerRequest>) => {
    const req = ev.data;
    if (!req || typeof req.id !== "number" || typeof req.cmd !== "string") {
      return;
    }
    queue = queue.then(async () => {
      try {
        const host = await getHost();
        const resp = host.handle(req);
        self.postMessage(resp);
      } catch (err) {
        self.postMessage({
          id: req.id,
          ok: false,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    });
  });
}
