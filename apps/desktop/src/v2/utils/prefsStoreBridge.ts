/**
 * Synchronous-read + write-through bridge migrating v2 UI preferences from
 * legacy `window.localStorage` onto `uiPrefsStore` (`tables::UI_PREFS`) and
 * `ephemeralSessionStore` (`tables::EPHEMERAL`).
 *
 * Why a two-tier mirror:
 * - React `useState(() => load*(...))` initializers require synchronous reads
 *   on mount without layout flicker.
 * - Durable persistence belongs in the `StorageBackend` plugin (`RedbStore` on
 *   native Tauri / `autocompare web`, or Wasm OPFS Web Worker in browser mode).
 * - On `hydratePrefsFromBackend()`, values stored in `uiPrefsStore` /
 *   `ephemeralSessionStore` take precedence; any remaining legacy `localStorage`
 *   keys are imported once into the backend store and removed from `localStorage`.
 */

import {
  ephemeralSessionStore,
  uiPrefsStore,
  type ScopedStoreClient,
  type StoreScope,
} from "../../ipc/store.ts";

export interface LegacyStorageLike {
  getItem(key: string): string | null;
  setItem?(key: string, value: string): void;
  removeItem?(key: string): void;
}

export interface PrefDescriptor {
  readonly scope: StoreScope;
  readonly storeKey: string;
  readonly legacyKey: string;
}

export const PREF_DESCRIPTORS = {
  homeSidebar: {
    scope: "ui_prefs",
    storeKey: "v2.home.sidebar",
    legacyKey: "autocompare.v2.home.sidebar.v1",
  },
  demoMode: {
    scope: "ui_prefs",
    storeKey: "v2.demoMode",
    legacyKey: "autocompare.v2.demoMode.v1",
  },
  pinnedSessions: {
    scope: "ui_prefs",
    storeKey: "v2.pinnedSessions",
    legacyKey: "autocompare:v2:pinnedSessions",
  },
  restoreLastSession: {
    scope: "ui_prefs",
    storeKey: "v2.restoreLastSession",
    legacyKey: "autocompare:v2:restoreLastSession",
  },
  lastSession: {
    scope: "ephemeral",
    storeKey: "v2.lastSession",
    legacyKey: "autocompare:v2:lastSession",
  },
  fileWatchMode: {
    scope: "ui_prefs",
    storeKey: "v2.fileWatchMode",
    legacyKey: "autocompare:v2:fileWatchMode",
  },
  keymap: {
    scope: "ui_prefs",
    storeKey: "v2.keymap",
    legacyKey: "autocompare:v2:keymap",
  },
  fileFormats: {
    scope: "ui_prefs",
    storeKey: "v2.fileFormats",
    legacyKey: "autocompare.v2.fileFormats",
  },
  vfsProfiles: {
    scope: "ui_prefs",
    storeKey: "v2.vfsProfiles",
    legacyKey: "autocompare.v2.vfsProfiles",
  },
} as const satisfies Record<string, PrefDescriptor>;

export const PREFS_HYDRATED_EVENT = "autocompare:prefs-hydrated";

interface ActiveStores {
  uiPrefs: ScopedStoreClient;
  ephemeral: ScopedStoreClient;
}

let activeStores: ActiveStores = {
  uiPrefs: uiPrefsStore,
  ephemeral: ephemeralSessionStore,
};

const uiMirror = new Map<string, string>();
const ephemeralMirror = new Map<string, string>();
const seededFromLegacy = new Set<string>();
const pendingWrites = new Set<Promise<void>>();
let hydrationPromise: Promise<HydratePrefsReport> | null = null;

function mirrorFor(scope: StoreScope): Map<string, string> {
  return scope === "ephemeral" ? ephemeralMirror : uiMirror;
}

function storeClientFor(scope: StoreScope): ScopedStoreClient {
  return scope === "ephemeral" ? activeStores.ephemeral : activeStores.uiPrefs;
}

function defaultLegacyStorage(): LegacyStorageLike | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage;
    }
    return null;
  } catch {
    return null;
  }
}

function cacheId(desc: PrefDescriptor): string {
  return `${desc.scope}:${desc.storeKey}`;
}

/**
 * Synchronously reads a preference value from the in-memory `uiPrefsStore` /
 * `ephemeralSessionStore` mirror, falling back once to any unmigrated legacy
 * `localStorage` entry before async hydration finishes.
 */
export function readPrefRaw(desc: PrefDescriptor): string | null {
  const mirror = mirrorFor(desc.scope);
  if (mirror.has(desc.storeKey)) {
    return mirror.get(desc.storeKey) ?? null;
  }
  const id = cacheId(desc);
  if (!seededFromLegacy.has(id)) {
    seededFromLegacy.add(id);
    const legacy = defaultLegacyStorage();
    if (legacy) {
      try {
        const legacyVal = legacy.getItem(desc.legacyKey);
        if (legacyVal !== null) {
          mirror.set(desc.storeKey, legacyVal);
          return legacyVal;
        }
      } catch {
        // Ignore private-browsing / sandbox storage errors
      }
    }
  }
  return null;
}

/**
 * Updates the synchronous mirror immediately and persists through `uiPrefsStore`
 * or `ephemeralSessionStore` without writing new keys into `window.localStorage`.
 */
export function writePrefRaw(desc: PrefDescriptor, value: string): void {
  const mirror = mirrorFor(desc.scope);
  seededFromLegacy.add(cacheId(desc));
  mirror.set(desc.storeKey, value);

  const legacy = defaultLegacyStorage();
  if (legacy?.removeItem) {
    try {
      legacy.removeItem(desc.legacyKey);
    } catch {
      // Ignore storage errors
    }
  }

  const client = storeClientFor(desc.scope);
  const task = client
    .putRaw(desc.storeKey, value)
    .catch(() => {
      // Non-fatal in disconnected browser contexts; in-memory mirror stays intact.
    })
    .finally(() => {
      pendingWrites.delete(task);
    });
  pendingWrites.add(task);
}

/** Waits for all queued write-through `store_put` calls to settle. */
export async function flushPendingPrefWrites(): Promise<void> {
  while (pendingWrites.size > 0) {
    await Promise.all(Array.from(pendingWrites));
  }
}

export interface HydratePrefsOptions {
  readonly uiPrefs?: ScopedStoreClient;
  readonly ephemeral?: ScopedStoreClient;
  readonly legacyStorage?: LegacyStorageLike | null;
  readonly force?: boolean;
}

export interface HydratePrefsReport {
  readonly hydratedKeys: string[];
  readonly migratedLegacyKeys: string[];
}

/**
 * Hydrates all v2 preferences from `uiPrefsStore` and `ephemeralSessionStore`,
 * performing a one-time backfill from legacy `localStorage` when backend keys
 * are absent, then removing migrated `localStorage` entries.
 */
export function hydratePrefsFromBackend(
  options: HydratePrefsOptions = {},
): Promise<HydratePrefsReport> {
  if (hydrationPromise !== null && !options.force) {
    return hydrationPromise;
  }

  const uiClient = options.uiPrefs ?? activeStores.uiPrefs;
  const ephClient = options.ephemeral ?? activeStores.ephemeral;
  const legacy =
    options.legacyStorage !== undefined ? options.legacyStorage : defaultLegacyStorage();

  const run = (async (): Promise<HydratePrefsReport> => {
    const hydratedKeys: string[] = [];
    const migratedLegacyKeys: string[] = [];
    const descriptors = Object.values(PREF_DESCRIPTORS);

    await Promise.all(
      descriptors.map(async (desc) => {
        const client = desc.scope === "ephemeral" ? ephClient : uiClient;
        const mirror = mirrorFor(desc.scope);
        seededFromLegacy.add(cacheId(desc));

        let backendVal: string | null = null;
        try {
          backendVal = await client.getRaw(desc.storeKey);
        } catch {
          backendVal = null;
        }

        if (backendVal !== null) {
          mirror.set(desc.storeKey, backendVal);
          hydratedKeys.push(desc.storeKey);
          if (legacy?.removeItem) {
            try {
              if (legacy.getItem(desc.legacyKey) !== null) {
                legacy.removeItem(desc.legacyKey);
              }
            } catch {
              // Ignore storage cleanup errors
            }
          }
          return;
        }

        if (legacy) {
          try {
            const legacyVal = legacy.getItem(desc.legacyKey);
            if (legacyVal !== null) {
              mirror.set(desc.storeKey, legacyVal);
              await client.putRaw(desc.storeKey, legacyVal);
              legacy.removeItem?.(desc.legacyKey);
              migratedLegacyKeys.push(desc.legacyKey);
              hydratedKeys.push(desc.storeKey);
            }
          } catch {
            // Keep mirror intact even if backend write fails
          }
        }
      }),
    );

    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(
        new CustomEvent(PREFS_HYDRATED_EVENT, {
          detail: { hydratedKeys, migratedLegacyKeys },
        }),
      );
      const km = uiMirror.get(PREF_DESCRIPTORS.keymap.storeKey);
      if (km !== undefined) {
        window.dispatchEvent(new CustomEvent("autocompare:keymap-changed", { detail: km }));
      }
      const fw = uiMirror.get(PREF_DESCRIPTORS.fileWatchMode.storeKey);
      if (fw !== undefined) {
        window.dispatchEvent(new CustomEvent("autocompare:filewatch-changed", { detail: fw }));
      }
    }

    return { hydratedKeys, migratedLegacyKeys };
  })();

  hydrationPromise = run;
  return run;
}

/** Overrides the backing `ScopedStoreClient`s (used by unit/integration tests). */
export function configurePrefsStores(next: Partial<ActiveStores>): void {
  activeStores = {
    uiPrefs: next.uiPrefs ?? activeStores.uiPrefs,
    ephemeral: next.ephemeral ?? activeStores.ephemeral,
  };
}

/** Resets mirrors, active store handles, and hydration state for deterministic unit tests. */
export function resetPrefsBridgeForTests(): void {
  uiMirror.clear();
  ephemeralMirror.clear();
  seededFromLegacy.clear();
  pendingWrites.clear();
  hydrationPromise = null;
  activeStores = {
    uiPrefs: uiPrefsStore,
    ephemeral: ephemeralSessionStore,
  };
}
