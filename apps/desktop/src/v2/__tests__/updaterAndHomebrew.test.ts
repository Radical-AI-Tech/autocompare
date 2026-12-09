import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  checkForAppUpdates,
  githubReleaseToTauriManifestJson,
  type UpdateCheckReport,
} from "../../ipc/updater.ts";

interface HomebrewCaskModule {
  extractExistingCaskSha256(raw: string): string;
  renderHomebrewCask(opts: {
    version: string;
    sha256?: string;
    repoSlug?: string;
  }): string;
}

interface UpdaterManifestModule {
  buildUpdaterManifest(opts: {
    assetsDir: string;
    version: string;
    tag?: string;
    repoSlug?: string;
    notes?: string;
  }): {
    version: string;
    notes: string;
    pub_date: string;
    release_url: string;
    platforms: Record<
      string,
      {
        url: string;
        signature: string;
        sha256: string;
        installer_url?: string;
        installer_sha256?: string;
      }
    >;
  };
}

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../../../..");

describe("Homebrew Cask & Tauri v2 OTA latest.json pipeline", () => {
  it("renders valid Homebrew Cask formula with exact 64-hex SHA-256 and preserves existing digest", async () => {
    const caskMod = (await import(
      pathToFileURL(path.join(REPO_ROOT, "scripts/update-homebrew-cask.mjs")).href
    )) as HomebrewCaskModule;

    const sampleSha = "a1b2c3d4".repeat(8);
    const rendered = caskMod.renderHomebrewCask({
      version: "1.2.0",
      sha256: sampleSha,
    });
    assert.ok(rendered.includes('cask "autocompare" do'));
    assert.ok(rendered.includes('version "1.2.0"'));
    assert.ok(rendered.includes(`sha256 "${sampleSha}"`));
    assert.ok(rendered.includes("AutoCompare-#{version}-macos-universal.dmg"));
    assert.equal(caskMod.extractExistingCaskSha256(rendered), sampleSha);

    const inRepoCask = fs.readFileSync(path.join(REPO_ROOT, "Casks/autocompare.rb"), "utf8");
    assert.ok(inRepoCask.includes('app "AutoCompare.app"'));
  });

  it("generates Tauri v2 latest.json for both unsigned DMG and signed .app.tar.gz+.sig releases", async () => {
    const manMod = (await import(
      pathToFileURL(path.join(REPO_ROOT, "scripts/generate-updater-manifest.mjs")).href
    )) as UpdaterManifestModule;

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "autocompare-ota-manifest-"));
    try {
      fs.writeFileSync(path.join(tmpDir, "AutoCompare-1.2.0-macos-universal.dmg"), "dmg-bytes");
      fs.writeFileSync(path.join(tmpDir, "AutoCompare_1.2.0_x64-setup.exe"), "exe-bytes");
      fs.writeFileSync(path.join(tmpDir, "AutoCompare_1.2.0_amd64.deb"), "deb-bytes");

      const unsignedManifest = manMod.buildUpdaterManifest({
        assetsDir: tmpDir,
        version: "1.2.0",
        tag: "v1.2.0",
      });
      assert.equal(unsignedManifest.version, "1.2.0");
      assert.ok(unsignedManifest.platforms["darwin-aarch64"]?.url.endsWith("AutoCompare-1.2.0-macos-universal.dmg"));
      assert.equal(unsignedManifest.platforms["darwin-universal"]?.sha256.length, 64);
      assert.equal(unsignedManifest.platforms["darwin-universal"]?.signature, "");
      assert.ok(unsignedManifest.platforms["windows-x86_64"]?.url.endsWith("_x64-setup.exe"));
      assert.ok(unsignedManifest.platforms["linux-x86_64"]?.url.endsWith("_amd64.deb"));

      // Add signed Tauri updater archive + .sig and verify latest.json promotes signed bundle
      fs.writeFileSync(path.join(tmpDir, "AutoCompare.app.tar.gz"), "signed-tar-bytes");
      fs.writeFileSync(path.join(tmpDir, "AutoCompare.app.tar.gz.sig"), "MINISIGN_SIG_PAYLOAD");

      const signedManifest = manMod.buildUpdaterManifest({
        assetsDir: tmpDir,
        version: "1.2.0",
        tag: "v1.2.0",
      });
      assert.ok(signedManifest.platforms["darwin-universal"]?.url.endsWith("AutoCompare.app.tar.gz"));
      assert.equal(signedManifest.platforms["darwin-universal"]?.signature, "MINISIGN_SIG_PAYLOAD");
      assert.ok(
        signedManifest.platforms["darwin-universal"]?.installer_url?.endsWith(
          "AutoCompare-1.2.0-macos-universal.dmg",
        ),
      );
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("converts GitHub Releases API payload into Tauri latest.json and detects available OTA update", async () => {
    const sampleSha = "f0e1d2c3".repeat(8);
    const ghHost = "github.com";
    const dmgUrl = `https://${ghHost}/Radical-AI-Tech/autocompare/releases/download/v1.9.0/AutoCompare-1.9.0-macos-universal.dmg`;
    const fakeRelease = {
      tag_name: "v1.9.0",
      published_at: "2026-12-09T11:00:00Z",
      body: "Universal notarized DMG + OTA update",
      draft: false,
      assets: [
        {
          name: "AutoCompare-1.9.0-macos-universal.dmg",
          browser_download_url: dmgUrl,
          digest: `sha256:${sampleSha}`,
        },
      ],
    };

    const manifestStr = githubReleaseToTauriManifestJson(fakeRelease);
    const parsed = JSON.parse(manifestStr) as {
      version: string;
      platforms: Record<string, { url: string; sha256: string }>;
    };
    assert.equal(parsed.version, "1.9.0");
    assert.equal(parsed.platforms["darwin-universal"]?.sha256, sampleSha);

    const report = await checkForAppUpdates({
      fetchFn: (async () =>
        ({
          ok: true,
          status: 200,
          json: async () => fakeRelease,
        }) as Response) as unknown as typeof fetch,
      invokeFn: async <T>(_cmd: string, args?: Record<string, unknown>) => {
        const m = JSON.parse(String(args?.["manifestJson"] ?? "{}")) as typeof parsed;
        const res: UpdateCheckReport = {
          currentVersion: "1.1.1",
          latestVersion: m.version,
          updateAvailable: true,
          pubDate: "2026-12-09T11:00:00Z",
          notes: "Universal notarized DMG + OTA update",
          platform: "darwin-universal",
          downloadUrl: m.platforms["darwin-universal"]?.url ?? "",
          sha256: m.platforms["darwin-universal"]?.sha256 ?? "",
          signed: false,
          releaseUrl: `https://${ghHost}/Radical-AI-Tech/autocompare/releases/tag/v1.9.0`,
          endpointUrl: `https://${ghHost}/Radical-AI-Tech/autocompare/releases/latest/download/latest.json`,
        };
        return res as unknown as T;
      },
    });
    assert.equal(report.updateAvailable, true);
    assert.equal(report.latestVersion, "1.9.0");
    assert.equal(report.sha256, sampleSha);
  });
});
