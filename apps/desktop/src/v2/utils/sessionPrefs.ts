import {
  ephemeralSessionStore,
  uiPrefsStore,
  type ScopedStoreClient,
} from "../../ipc/store.ts";
import type { SessionKind } from "../types.ts";
import {
  PREF_DESCRIPTORS,
  readPrefRaw,
  writePrefRaw,
} from "./prefsStoreBridge.ts";

export type FileWatchMode = "prompt" | "auto" | "off";

export interface LastSessionSnapshot {
  readonly kind: Exclude<SessionKind, "home">;
  readonly leftPath: string;
  readonly rightPath: string;
  readonly title: string;
}

function parsePinnedIds(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((v): v is string => typeof v === "string")
      : [];
  } catch {
    return [];
  }
}

export function loadPinnedSessionIds(): string[] {
  return parsePinnedIds(readPrefRaw(PREF_DESCRIPTORS.pinnedSessions));
}

export function savePinnedSessionIds(ids: readonly string[]): void {
  writePrefRaw(
    PREF_DESCRIPTORS.pinnedSessions,
    JSON.stringify(Array.from(new Set(ids))),
  );
}

export async function loadPinnedSessionIdsAsync(
  store: ScopedStoreClient = uiPrefsStore,
): Promise<string[]> {
  return parsePinnedIds(await store.getRaw(PREF_DESCRIPTORS.pinnedSessions.storeKey));
}

export function togglePinnedId(current: readonly string[], id: string): string[] {
  return current.includes(id) ? current.filter((x) => x !== id) : [id, ...current];
}

export function sortSessionsWithPins<T extends { readonly id: string }>(
  items: readonly T[],
  pinnedIds: readonly string[],
): T[] {
  const pinnedSet = new Set(pinnedIds);
  const pinned: T[] = [];
  const rest: T[] = [];
  for (const item of items) {
    if (pinnedSet.has(item.id)) pinned.push(item);
    else rest.push(item);
  }
  return [...pinned, ...rest];
}

export function isRestoreLastSessionEnabled(): boolean {
  return readPrefRaw(PREF_DESCRIPTORS.restoreLastSession) === "1";
}

export function setRestoreLastSessionEnabled(enabled: boolean): void {
  writePrefRaw(PREF_DESCRIPTORS.restoreLastSession, enabled ? "1" : "0");
}

export function saveLastSessionSnapshot(snapshot: LastSessionSnapshot): void {
  writePrefRaw(PREF_DESCRIPTORS.lastSession, JSON.stringify(snapshot));
}

function parseLastSessionSnapshot(raw: string | null): LastSessionSnapshot | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<LastSessionSnapshot>;
    if (!parsed || typeof parsed.kind !== "string" || typeof parsed.title !== "string") {
      return null;
    }
    return {
      kind: parsed.kind as Exclude<SessionKind, "home">,
      leftPath: typeof parsed.leftPath === "string" ? parsed.leftPath : "",
      rightPath: typeof parsed.rightPath === "string" ? parsed.rightPath : "",
      title: parsed.title,
    };
  } catch {
    return null;
  }
}

export function loadLastSessionSnapshot(): LastSessionSnapshot | null {
  return parseLastSessionSnapshot(readPrefRaw(PREF_DESCRIPTORS.lastSession));
}

export async function loadLastSessionSnapshotAsync(
  store: ScopedStoreClient = ephemeralSessionStore,
): Promise<LastSessionSnapshot | null> {
  return parseLastSessionSnapshot(
    await store.getRaw(PREF_DESCRIPTORS.lastSession.storeKey),
  );
}

export function normalizeFileWatchMode(raw: unknown): FileWatchMode {
  if (raw === "auto" || raw === "off" || raw === "prompt") return raw;
  return "prompt";
}

export function loadFileWatchMode(): FileWatchMode {
  return normalizeFileWatchMode(readPrefRaw(PREF_DESCRIPTORS.fileWatchMode));
}

export function saveFileWatchMode(mode: FileWatchMode): void {
  const safe = normalizeFileWatchMode(mode);
  writePrefRaw(PREF_DESCRIPTORS.fileWatchMode, safe);
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent("autocompare:filewatch-changed", { detail: safe }));
  }
}

export interface RecentSessionEntry {
  readonly id: string;
  readonly kind: Exclude<SessionKind, "home">;
  readonly leftPath: string;
  readonly rightPath: string;
  readonly title: string;
  readonly openedAt: number;
}

const RECENT_SESSIONS_KEY = "autocompare.v2.recentSessions";
const MAX_RECENT_SESSIONS = 20;
export const RECENT_SESSIONS_CHANGED_EVENT = "autocompare:recent-sessions-changed";

function getBrowserStorage(): Storage | null {
  try {
    return typeof window !== "undefined" && window.localStorage ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function loadRecentSessions(): RecentSessionEntry[] {
  const storage = getBrowserStorage();
  if (!storage) return [];
  try {
    const raw = storage.getItem(RECENT_SESSIONS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is RecentSessionEntry =>
        typeof item === "object" &&
        item !== null &&
        typeof (item as RecentSessionEntry).id === "string" &&
        typeof (item as RecentSessionEntry).kind === "string" &&
        typeof (item as RecentSessionEntry).title === "string",
    );
  } catch {
    return [];
  }
}

function saveRecentSessions(items: readonly RecentSessionEntry[]): void {
  const storage = getBrowserStorage();
  if (storage) {
    try {
      storage.setItem(RECENT_SESSIONS_KEY, JSON.stringify(items));
    } catch {
      // Ignore quota/storage errors
    }
  }
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent(RECENT_SESSIONS_CHANGED_EVENT));
  }
}

export function recordRecentSession(
  entry: Omit<RecentSessionEntry, "id" | "openedAt">,
): RecentSessionEntry[] {
  const current = loadRecentSessions();
  const deduped = current.filter(
    (r) => !(r.kind === entry.kind && r.leftPath === entry.leftPath && r.rightPath === entry.rightPath),
  );
  const nextItem: RecentSessionEntry = {
    id: `${entry.kind}:${entry.leftPath}:${entry.rightPath}`,
    kind: entry.kind,
    leftPath: entry.leftPath,
    rightPath: entry.rightPath,
    title: entry.title,
    openedAt: Date.now(),
  };
  const next = [nextItem, ...deduped].slice(0, MAX_RECENT_SESSIONS);
  saveRecentSessions(next);
  return next;
}

export function removeRecentSession(id: string): RecentSessionEntry[] {
  const next = loadRecentSessions().filter((r) => r.id !== id);
  saveRecentSessions(next);
  return next;
}
