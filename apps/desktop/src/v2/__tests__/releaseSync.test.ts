import assert from "node:assert/strict";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { APP_VERSION } from "../version.ts";

interface ReleaseScriptModule {
  normalizeVersion(raw: string): string;
  renderDownloadsBlock(version: string): string;
  verifyRepoVersionSync(
    rootDir?: string,
    expectTag?: string | null,
  ): {
    ok: boolean;
    version: string;
    tag: string;
    drifts: string[];
  };
}

async function loadReleaseModule(): Promise<ReleaseScriptModule> {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const scriptPath = path.resolve(here, "../../../../../scripts/release.mjs");
  return (await import(pathToFileURL(scriptPath).href)) as ReleaseScriptModule;
}

describe("Release & README version synchronization gate", () => {
  it("keeps Cargo.toml, tauri.conf.json, package.json, snapcraft.yaml, APP_VERSION, and README.md in lockstep", async () => {
    const mod = await loadReleaseModule();
    const res = mod.verifyRepoVersionSync();
    assert.equal(
      res.ok,
      true,
      `Version drift detected:\n${res.drifts.join("\n")}\nRun: node scripts/release.mjs ${res.version}`,
    );
    assert.equal(APP_VERSION, res.version);
  });

  it("validates semantic versions and renders deterministic README release blocks", async () => {
    const mod = await loadReleaseModule();
    assert.equal(mod.normalizeVersion("v1.2.3"), "1.2.3");
    assert.equal(mod.normalizeVersion("1.2.3-rc.1"), "1.2.3-rc.1");
    assert.throws(() => mod.normalizeVersion("invalid"));

    const downloads = mod.renderDownloadsBlock("1.2.3");
    assert.ok(downloads.includes("releases/tag/v1.2.3"));
    assert.ok(downloads.includes("AutoCompare-1.2.3-macos-universal.dmg"));
    assert.ok(downloads.includes("AutoCompare_1.2.3_x64-setup.exe"));
    assert.ok(downloads.includes("AutoCompare_1.2.3_amd64.deb"));
    assert.ok(downloads.includes("autocompare-store-redb-wasm-v1.2.3.tar.gz"));
    assert.ok(downloads.includes("SHA256SUMS.txt"));
  });
});
