import assert from "node:assert/strict";
import test from "node:test";
import { mockInvoke } from "../../ipc/mockAdapter.ts";
import { createScopedStore } from "../../ipc/store.ts";

test("StorageBackend frontend client isolates ui_prefs and ephemeral scopes", async () => {
  const uiPrefs = createScopedStore("ui_prefs", mockInvoke);
  const ephemeral = createScopedStore("ephemeral", mockInvoke);

  await uiPrefs.del("layout.density");
  await ephemeral.del("layout.density");

  assert.equal(await uiPrefs.getRaw("layout.density"), null);
  assert.deepEqual(await ephemeral.list(), []);

  await uiPrefs.putJson("layout.density", { mode: "compact", sidebar: 280 });
  await ephemeral.putRaw("layout.density", "override-tab-1");
  await ephemeral.putRaw("active.cursor", "row:42");

  assert.deepEqual(await uiPrefs.getJson("layout.density"), {
    mode: "compact",
    sidebar: 280,
  });
  assert.equal(await ephemeral.getRaw("layout.density"), "override-tab-1");
  assert.deepEqual(await ephemeral.list(), ["active.cursor", "layout.density"]);

  await ephemeral.del("active.cursor");
  await ephemeral.del("active.cursor"); // idempotent
  assert.deepEqual(await ephemeral.list(), ["layout.density"]);

  await uiPrefs.del("layout.density");
  await ephemeral.del("layout.density");
});
