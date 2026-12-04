/**
 * Unified frontend client for the compile-time `StorageBackend` plugin
 * (`crates/store-api` -> `RedbStore` / `MemoryStore`).
 *
 * Works identically across all 3 AutoCompare transports (`ipc/client.ts`):
 * 1. Tauri v2 Desktop (`src-tauri` -> `Box<dyn StorageBackend>`)
 * 2. Local Web Server (`autocompare web` -> `ServerConfig::with_store(...)`)
 * 3. Browser Preview / Unit Tests (`mockAdapter.ts` fallback)
 *
 * Neither this module nor any React view knows which concrete storage
 * engine (`store-redb`, `MemoryStore`, OPFS, etc.) is active at runtime.
 */

export type StoreScope = "ui_prefs" | "ephemeral";

export type StoreInvoker = <T>(
  cmd: string,
  args?: Record<string, unknown>,
) => Promise<T>;

async function defaultInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const { invoke } = await import("./client.ts");
  return invoke<T>(cmd, args);
}

/** Fetches a string value from `scope` (`null` when absent). */
export function storeGet(
  scope: StoreScope,
  key: string,
  invoker: StoreInvoker = defaultInvoke,
): Promise<string | null> {
  return invoker<string | null>("store_get", { scope, key });
}

/** Writes or overwrites a string value under `(scope, key)`. */
export async function storePut(
  scope: StoreScope,
  key: string,
  value: string,
  invoker: StoreInvoker = defaultInvoke,
): Promise<void> {
  await invoker<null>("store_put", { scope, key, value });
}

/** Deletes `(scope, key)` idempotently. */
export async function storeDel(
  scope: StoreScope,
  key: string,
  invoker: StoreInvoker = defaultInvoke,
): Promise<void> {
  await invoker<null>("store_del", { scope, key });
}

/** Lists all keys stored in `scope` in ascending lexicographical order. */
export function storeList(
  scope: StoreScope,
  invoker: StoreInvoker = defaultInvoke,
): Promise<string[]> {
  return invoker<string[]>("store_list", { scope });
}

/** Typed JSON convenience view bound to a specific `StoreScope`. */
export interface ScopedStoreClient {
  readonly scope: StoreScope;
  getRaw(key: string): Promise<string | null>;
  putRaw(key: string, value: string): Promise<void>;
  getJson<T>(key: string): Promise<T | null>;
  putJson<T>(key: string, value: T): Promise<void>;
  del(key: string): Promise<void>;
  list(): Promise<string[]>;
}

export function createScopedStore(
  scope: StoreScope,
  invoker: StoreInvoker = defaultInvoke,
): ScopedStoreClient {
  return {
    scope,
    getRaw: (key) => storeGet(scope, key, invoker),
    putRaw: (key, value) => storePut(scope, key, value, invoker),
    async getJson<T>(key: string): Promise<T | null> {
      const raw = await storeGet(scope, key, invoker);
      if (raw === null) return null;
      return JSON.parse(raw) as T;
    },
    async putJson<T>(key: string, value: T): Promise<void> {
      await storePut(scope, key, JSON.stringify(value), invoker);
    },
    del: (key) => storeDel(scope, key, invoker),
    list: () => storeList(scope, invoker),
  };
}

/** Persistent cross-restart UI preferences (`tables::UI_PREFS`). */
export const uiPrefsStore: ScopedStoreClient = createScopedStore("ui_prefs");

/** Ephemeral session/tab-scoped key-value store (`tables::EPHEMERAL`). */
export const ephemeralSessionStore: ScopedStoreClient = createScopedStore("ephemeral");
