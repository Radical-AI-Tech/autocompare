import assert from "node:assert/strict";
import { beforeEach, describe, it } from "node:test";
import { createScopedStore, type StoreScope } from "../../ipc/store.ts";
import {
  DEFAULT_FILE_FORMATS,
  loadFileFormats,
  loadFileFormatsAsync,
  loadVfsProfiles,
  loadVfsProfilesAsync,
  saveFileFormats,
  saveVfsProfiles,
} from "../utils/formatsAndProfiles.ts";
import {
  loadDemoModePref,
  loadDemoModePrefAsync,
  loadHomeSidebarPrefs,
  loadHomeSidebarPrefsAsync,
  saveDemoModePref,
  saveHomeSidebarPrefs,
} from "../utils/homePrefs.ts";
import {
  loadKeymapPreset,
  loadKeymapPresetAsync,
  saveKeymapPreset,
} from "../utils/keymap.ts";
import {
  PREF_DESCRIPTORS,
  configurePrefsStores,
  flushPendingPrefWrites,
  hydratePrefsFromBackend,
  resetPrefsBridgeForTests,
} from "../utils/prefsStoreBridge.ts";
import {
  isRestoreLastSessionEnabled,
  loadFileWatchMode,
  loadLastSessionSnapshot,
  loadLastSessionSnapshotAsync,
  loadPinnedSessionIds,
  loadPinnedSessionIdsAsync,
  saveFileWatchMode,
  saveLastSessionSnapshot,
  savePinnedSessionIds,
  setRestoreLastSessionEnabled,
} from "../utils/sessionPrefs.ts";

class MemoryLegacyStorage {
  private readonly map = new Map<string, string>();
  getItem(key: string): string | null {
    return this.map.has(key) ? (this.map.get(key) ?? null) : null;
  }
  setItem(key: string, value: string): void {
    this.map.set(key, value);
  }
  removeItem(key: string): void {
    this.map.delete(key);
  }
  size(): number {
    return this.map.size;
  }
}

function createInMemoryStorePair() {
  const buckets: Record<StoreScope, Map<string, string>> = {
    ui_prefs: new Map<string, string>(),
    ephemeral: new Map<string, string>(),
  };

  const invoker = async <T>(
    cmd: string,
    args?: Record<string, unknown>,
  ): Promise<T> => {
    const scope = args?.["scope"] as StoreScope;
    const key = args?.["key"] as string;
    const bucket = buckets[scope];
    if (cmd === "store_get") {
      return (bucket.get(key) ?? null) as unknown as T;
    }
    if (cmd === "store_put") {
      bucket.set(key, String(args?.["value"] ?? ""));
      return null as unknown as T;
    }
    if (cmd === "store_del") {
      bucket.delete(key);
      return null as unknown as T;
    }
    if (cmd === "store_list") {
      return Array.from(bucket.keys()).sort() as unknown as T;
    }
    throw new Error(`unexpected cmd ${cmd}`);
  };

  return {
    buckets,
    uiPrefs: createScopedStore("ui_prefs", invoker),
    ephemeral: createScopedStore("ephemeral", invoker),
  };
}

describe("Task 1 — v2/utils localStorage -> uiPrefsStore / ephemeralSessionStore migration", () => {
  beforeEach(() => {
    resetPrefsBridgeForTests();
  });

  it("migrates legacy localStorage keys once into uiPrefsStore & ephemeralSessionStore and deletes legacy entries", async () => {
    const { uiPrefs, ephemeral, buckets } = createInMemoryStorePair();
    configurePrefsStores({ uiPrefs, ephemeral });

    const legacy = new MemoryLegacyStorage();
    legacy.setItem(
      PREF_DESCRIPTORS.homeSidebar.legacyKey,
      JSON.stringify({ open: false, width: 320 }),
    );
    legacy.setItem(PREF_DESCRIPTORS.demoMode.legacyKey, "1");
    legacy.setItem(
      PREF_DESCRIPTORS.pinnedSessions.legacyKey,
      JSON.stringify(["sess-a", "sess-b"]),
    );
    legacy.setItem(PREF_DESCRIPTORS.restoreLastSession.legacyKey, "1");
    legacy.setItem(
      PREF_DESCRIPTORS.lastSession.legacyKey,
      JSON.stringify({
        kind: "table",
        leftPath: "/tmp/l.csv",
        rightPath: "/tmp/r.csv",
        title: "CSV Diff",
      }),
    );
    legacy.setItem(PREF_DESCRIPTORS.fileWatchMode.legacyKey, "auto");
    legacy.setItem(PREF_DESCRIPTORS.keymap.legacyKey, "vim");

    const report = await hydratePrefsFromBackend({
      uiPrefs,
      ephemeral,
      legacyStorage: legacy,
      force: true,
    });

    assert.equal(report.migratedLegacyKeys.length, 7);
    assert.equal(legacy.size(), 0, "all migrated legacy localStorage keys must be cleaned up");

    // Synchronous getters read the hydrated values immediately
    assert.deepEqual(loadHomeSidebarPrefs(), { open: false, width: 320 });
    assert.equal(loadDemoModePref(), true);
    assert.deepEqual(loadPinnedSessionIds(), ["sess-a", "sess-b"]);
    assert.equal(isRestoreLastSessionEnabled(), true);
    assert.deepEqual(loadLastSessionSnapshot(), {
      kind: "table",
      leftPath: "/tmp/l.csv",
      rightPath: "/tmp/r.csv",
      title: "CSV Diff",
    });
    assert.equal(loadFileWatchMode(), "auto");
    assert.equal(loadKeymapPreset(), "vim");

    // Underlying ui_prefs vs ephemeral scopes are strictly isolated
    assert.equal(buckets.ui_prefs.has("v2.lastSession"), false);
    assert.equal(buckets.ephemeral.has("v2.lastSession"), true);
    assert.deepEqual(await loadHomeSidebarPrefsAsync(uiPrefs), { open: false, width: 320 });
    assert.equal(await loadDemoModePrefAsync(uiPrefs), true);
    assert.deepEqual(await loadPinnedSessionIdsAsync(uiPrefs), ["sess-a", "sess-b"]);
    assert.equal(await loadKeymapPresetAsync(uiPrefs), "vim");
    assert.deepEqual(await loadLastSessionSnapshotAsync(ephemeral), {
      kind: "table",
      leftPath: "/tmp/l.csv",
      rightPath: "/tmp/r.csv",
      title: "CSV Diff",
    });
  });

  it("prefers existing uiPrefsStore values over stale legacy localStorage and cleans up stale legacy keys", async () => {
    const { uiPrefs, ephemeral } = createInMemoryStorePair();
    configurePrefsStores({ uiPrefs, ephemeral });

    await uiPrefs.putRaw(PREF_DESCRIPTORS.keymap.storeKey, "emacs");
    const legacy = new MemoryLegacyStorage();
    legacy.setItem(PREF_DESCRIPTORS.keymap.legacyKey, "bc");

    const report = await hydratePrefsFromBackend({
      uiPrefs,
      ephemeral,
      legacyStorage: legacy,
      force: true,
    });

    assert.equal(report.migratedLegacyKeys.length, 0);
    assert.equal(loadKeymapPreset(), "emacs");
    assert.equal(legacy.getItem(PREF_DESCRIPTORS.keymap.legacyKey), null);
  });

  it("writes through to uiPrefsStore / ephemeralSessionStore on save*() without writing to localStorage", async () => {
    const { uiPrefs, ephemeral } = createInMemoryStorePair();
    configurePrefsStores({ uiPrefs, ephemeral });

    saveHomeSidebarPrefs({ open: true, width: 390 });
    saveDemoModePref(true);
    savePinnedSessionIds(["s1", "s2", "s1"]);
    setRestoreLastSessionEnabled(true);
    saveLastSessionSnapshot({
      kind: "hex",
      leftPath: "/a.bin",
      rightPath: "/b.bin",
      title: "Hex Pair",
    });
    saveFileWatchMode("off");
    saveKeymapPreset("bc");
    saveFileFormats([
      {
        ...DEFAULT_FILE_FORMATS[0]!,
        name: "Custom Shell",
      },
    ]);
    saveVfsProfiles([
      {
        id: "prod-sftp",
        name: "Prod SFTP",
        anonymousEmail: "ops@example.com",
        sshPrivateKeyPath: "~/.ssh/id_ed25519",
        sslClientCertPath: "",
        asciiTypes: ["*.toml"],
        timeoutSecs: 15,
        transferMode: "binary",
        preserveTimestamps: false,
      },
    ]);

    await flushPendingPrefWrites();

    assert.deepEqual(await loadHomeSidebarPrefsAsync(uiPrefs), { open: true, width: 390 });
    assert.equal(await loadDemoModePrefAsync(uiPrefs), true);
    assert.deepEqual(await loadPinnedSessionIdsAsync(uiPrefs), ["s1", "s2"]);
    assert.equal(await uiPrefs.getRaw(PREF_DESCRIPTORS.restoreLastSession.storeKey), "1");
    assert.equal(await uiPrefs.getRaw(PREF_DESCRIPTORS.fileWatchMode.storeKey), "off");
    assert.equal(await loadKeymapPresetAsync(uiPrefs), "bc");
    assert.equal((await loadFileFormatsAsync(uiPrefs))[0]?.name, "Custom Shell");
    assert.equal((await loadVfsProfilesAsync(uiPrefs))[0]?.id, "prod-sftp");
    assert.equal((await loadLastSessionSnapshotAsync(ephemeral))?.kind, "hex");
    assert.equal(loadFileFormats()[0]?.name, "Custom Shell");
    assert.equal(loadVfsProfiles()[0]?.id, "prod-sftp");
  });
});
