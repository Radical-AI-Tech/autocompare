/**
 * Main-thread async RPC bridge to `opfsStoreWorker.ts` (Dedicated Web Worker + OPFS).
 *
 * Keeps `FileSystemSyncAccessHandle` + Wasm `RedbStore` off the UI thread while
 * exposing a clean `opfsInvoke<T>(cmd, args)` promise client with correlation IDs,
 * startup handshake verification, and graceful fallback when OPFS is unavailable.
 */

import {
  isStorageIpcCommand,
  type OpfsEngineKind,
  type OpfsWorkerRequest,
  type OpfsWorkerResponse,
} from "./opfsWorkerCore.ts";

export { isStorageIpcCommand };

export interface MessageEndpointLike {
  postMessage(message: OpfsWorkerRequest): void;
  addEventListener(
    type: "message" | "error",
    listener: (ev: { readonly data?: OpfsWorkerResponse }) => void,
  ): void;
  terminate?(): void;
}

export interface OpfsBridgeClient {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  ping(): Promise<{ status: string; engine: OpfsEngineKind }>;
  dispose(): void;
}

export function createOpfsBridgeClient(
  endpoint: MessageEndpointLike,
  timeoutMs = 8000,
): OpfsBridgeClient {
  let nextId = 1;
  const inflight = new Map<
    number,
    {
      resolve: (val: unknown) => void;
      reject: (err: Error) => void;
      timer: ReturnType<typeof setTimeout>;
    }
  >();

  endpoint.addEventListener("message", (ev) => {
    const msg = ev.data;
    if (!msg || typeof msg.id !== "number") return;
    const entry = inflight.get(msg.id);
    if (!entry) return;
    inflight.delete(msg.id);
    clearTimeout(entry.timer);
    if (msg.ok) {
      entry.resolve(msg.result);
    } else {
      entry.reject(new Error(msg.error ?? "OPFS worker request failed"));
    }
  });

  endpoint.addEventListener("error", () => {
    for (const [, entry] of inflight) {
      clearTimeout(entry.timer);
      entry.reject(new Error("OPFS Dedicated Worker crashed"));
    }
    inflight.clear();
  });

  function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    const id = nextId;
    nextId += 1;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        inflight.delete(id);
        reject(new Error(`OPFS worker timed out on '${cmd}' after ${timeoutMs}ms`));
      }, timeoutMs);
      inflight.set(id, {
        resolve: resolve as (val: unknown) => void,
        reject,
        timer,
      });
      endpoint.postMessage({ id, cmd, args });
    });
  }

  return {
    invoke,
    ping: () => invoke<{ status: string; engine: OpfsEngineKind }>("opfs_ping", {}),
    dispose(): void {
      for (const [, entry] of inflight) {
        clearTimeout(entry.timer);
        entry.reject(new Error("OPFS bridge disposed"));
      }
      inflight.clear();
      endpoint.terminate?.();
    },
  };
}

let singletonPromise: Promise<OpfsBridgeClient | null> | null = null;

/**
 * Returns `true` when running in a browser context outside Tauri with both
 * `Worker` and `navigator.storage.getDirectory` (Origin Private File System) support.
 */
export function canUseBrowserOpfsWorker(): boolean {
  if (typeof window === "undefined") return false;
  const w = window as unknown as Record<string, unknown>;
  if (w["__TAURI_INTERNALS__"] !== undefined || w["__TAURI__"] !== undefined) {
    return false;
  }
  if (typeof Worker !== "function") return false;
  if (
    typeof navigator === "undefined" ||
    !navigator.storage ||
    typeof navigator.storage.getDirectory !== "function"
  ) {
    return false;
  }
  return true;
}

export function getBrowserOpfsBridge(): Promise<OpfsBridgeClient | null> {
  if (singletonPromise !== null) {
    return singletonPromise;
  }
  if (!canUseBrowserOpfsWorker()) {
    singletonPromise = Promise.resolve(null);
    return singletonPromise;
  }

  singletonPromise = (async (): Promise<OpfsBridgeClient | null> => {
    let worker: Worker | null = null;
    let client: OpfsBridgeClient | null = null;
    try {
      worker = new Worker(new URL("./opfsStoreWorker.ts", import.meta.url), {
        type: "module",
      });
      client = createOpfsBridgeClient(worker as unknown as MessageEndpointLike, 5000);
      await client.ping();
      return client;
    } catch {
      try {
        if (client !== null) {
          client.dispose();
        } else {
          worker?.terminate();
        }
      } catch {
        // Best-effort worker cleanup before fallback
      }
      return null;
    }
  })();

  return singletonPromise;
}

/** Resets or injects a singleton OPFS bridge client (used by unit tests). */
export function __setBrowserOpfsBridgeForTests(
  client: OpfsBridgeClient | null,
): void {
  singletonPromise = client !== null ? Promise.resolve(client) : null;
}
