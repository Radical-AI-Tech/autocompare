import type { ScopedStoreClient } from "../../ipc/store.ts";
import { uiPrefsStore } from "../../ipc/store.ts";
import {
  PREF_DESCRIPTORS,
  readPrefRaw,
  writePrefRaw,
} from "./prefsStoreBridge.ts";

export const MIN_SIDEBAR_WIDTH = 220;
export const MAX_SIDEBAR_WIDTH = 420;
export const DEFAULT_SIDEBAR_WIDTH = 272;

const HOME_SIDEBAR_STORAGE_KEY = PREF_DESCRIPTORS.homeSidebar.legacyKey;
const DEMO_MODE_STORAGE_KEY = PREF_DESCRIPTORS.demoMode.legacyKey;

export interface HomeSidebarPrefs {
  readonly open: boolean;
  readonly width: number;
}

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return DEFAULT_SIDEBAR_WIDTH;
  return Math.round(Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, width)));
}

function parseSidebarPrefs(raw: string | null): HomeSidebarPrefs {
  const fallback: HomeSidebarPrefs = { open: true, width: DEFAULT_SIDEBAR_WIDTH };
  if (!raw) return fallback;
  try {
    const parsed = JSON.parse(raw) as Partial<HomeSidebarPrefs> | null;
    if (!parsed || typeof parsed !== "object") return fallback;
    return {
      open: typeof parsed.open === "boolean" ? parsed.open : true,
      width:
        typeof parsed.width === "number"
          ? clampSidebarWidth(parsed.width)
          : DEFAULT_SIDEBAR_WIDTH,
    };
  } catch {
    return fallback;
  }
}

export function loadHomeSidebarPrefs(
  storage?: Pick<Storage, "getItem"> | null,
): HomeSidebarPrefs {
  if (storage !== undefined) {
    if (!storage) return { open: true, width: DEFAULT_SIDEBAR_WIDTH };
    try {
      return parseSidebarPrefs(storage.getItem(HOME_SIDEBAR_STORAGE_KEY));
    } catch {
      return { open: true, width: DEFAULT_SIDEBAR_WIDTH };
    }
  }
  return parseSidebarPrefs(readPrefRaw(PREF_DESCRIPTORS.homeSidebar));
}

export function saveHomeSidebarPrefs(
  prefs: HomeSidebarPrefs,
  storage?: Pick<Storage, "setItem"> | null,
): void {
  const safe: HomeSidebarPrefs = {
    open: Boolean(prefs.open),
    width: clampSidebarWidth(prefs.width),
  };
  const encoded = JSON.stringify(safe);
  if (storage !== undefined) {
    if (!storage) return;
    try {
      storage.setItem(HOME_SIDEBAR_STORAGE_KEY, encoded);
    } catch {
      // Ignore quota or private browsing storage failures
    }
    return;
  }
  writePrefRaw(PREF_DESCRIPTORS.homeSidebar, encoded);
}

export async function loadHomeSidebarPrefsAsync(
  store: ScopedStoreClient = uiPrefsStore,
): Promise<HomeSidebarPrefs> {
  const raw = await store.getRaw(PREF_DESCRIPTORS.homeSidebar.storeKey);
  return parseSidebarPrefs(raw);
}

export function loadDemoModePref(
  storage?: Pick<Storage, "getItem"> | null,
): boolean {
  if (storage !== undefined) {
    if (!storage) return false;
    try {
      return storage.getItem(DEMO_MODE_STORAGE_KEY) === "1";
    } catch {
      return false;
    }
  }
  return readPrefRaw(PREF_DESCRIPTORS.demoMode) === "1";
}

export function saveDemoModePref(
  enabled: boolean,
  storage?: Pick<Storage, "setItem"> | null,
): void {
  const encoded = enabled ? "1" : "0";
  if (storage !== undefined) {
    if (!storage) return;
    try {
      storage.setItem(DEMO_MODE_STORAGE_KEY, encoded);
    } catch {
      // Ignore quota or private browsing storage failures
    }
    return;
  }
  writePrefRaw(PREF_DESCRIPTORS.demoMode, encoded);
}

export async function loadDemoModePrefAsync(
  store: ScopedStoreClient = uiPrefsStore,
): Promise<boolean> {
  return (await store.getRaw(PREF_DESCRIPTORS.demoMode.storeKey)) === "1";
}
