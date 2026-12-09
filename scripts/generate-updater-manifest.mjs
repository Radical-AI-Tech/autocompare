#!/usr/bin/env node
/**
 * Tauri v2 OTA Static Updater Manifest Generator (`latest.json`).
 *
 * Scans `release-assets/` produced by `release-cross-platform.yml` and generates a
 * Tauri v2-compatible `latest.json` manifest published to GitHub Releases
 * (`.../releases/latest/download/latest.json`).
 *
 * Supports two modes seamlessly:
 * 1. Signed Tauri updater archives (`.app.tar.gz` + `.sig`, `.nsis.zip` + `.sig`,
 *    `.AppImage.tar.gz` + `.sig`) when `TAURI_SIGNING_PRIVATE_KEY` is configured.
 * 2. SHA-256-verified installer OTA fallback (`.dmg`, `-setup.exe`, `.deb`) so
 *    macOS DMG installs receive in-app OTA update notifications & verified downloads
 *    even before Tauri minisign keys are configured.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const GH_HOST = "github.com";
const DEFAULT_REPO = "Radical-AI-Tech/autocompare";

export function sha256FileHex(filePath) {
  const hash = crypto.createHash("sha256");
  hash.update(fs.readFileSync(filePath));
  return hash.digest("hex");
}

function findFirstMatching(files, predicate) {
  return files.find(predicate) ?? null;
}

export function buildUpdaterManifest({
  assetsDir,
  version,
  tag,
  repoSlug = DEFAULT_REPO,
  notes = null,
  pubDate = new Date().toISOString(),
}) {
  const cleanVer = String(version ?? "").trim().replace(/^v/, "");
  if (!cleanVer) {
    throw new Error("buildUpdaterManifest requires a non-empty version");
  }
  const releaseTag = tag ? (String(tag).startsWith("v") ? String(tag) : `v${tag}`) : `v${cleanVer}`;
  const entries = fs.existsSync(assetsDir) ? fs.readdirSync(assetsDir).sort() : [];
  const dlBase = `https://${GH_HOST}/${repoSlug}/releases/download/${releaseTag}`;
  const releasePageUrl = `https://${GH_HOST}/${repoSlug}/releases/tag/${releaseTag}`;

  const readSigIfPresent = (assetName) => {
    if (!assetName) return "";
    const sigPath = path.join(assetsDir, `${assetName}.sig`);
    if (fs.existsSync(sigPath)) {
      return fs.readFileSync(sigPath, "utf8").trim();
    }
    return "";
  };

  const makePlatformEntry = (updaterAsset, installerAsset) => {
    const primary = updaterAsset && readSigIfPresent(updaterAsset) ? updaterAsset : installerAsset;
    if (!primary) return null;
    const primaryPath = path.join(assetsDir, primary);
    const primarySha = sha256FileHex(primaryPath);
    const sig = readSigIfPresent(primary);
    const entry = {
      url: `${dlBase}/${primary}`,
      signature: sig,
      sha256: primarySha,
    };
    if (installerAsset) {
      const instSha =
        installerAsset === primary
          ? primarySha
          : sha256FileHex(path.join(assetsDir, installerAsset));
      entry.installer_url = `${dlBase}/${installerAsset}`;
      entry.installer_sha256 = instSha;
    }
    return entry;
  };

  const macUpdaterTar = findFirstMatching(
    entries,
    (n) => n.endsWith(".app.tar.gz") && !n.endsWith(".sig"),
  );
  const macUniversalDmg = findFirstMatching(entries, (n) =>
    /^AutoCompare-.*-macos-universal\.dmg$/.test(n),
  );
  const macArmDmg =
    findFirstMatching(entries, (n) => /^AutoCompare-.*-macos-aarch64\.dmg$/.test(n)) ??
    macUniversalDmg;
  const macX64Dmg =
    findFirstMatching(entries, (n) => /^AutoCompare-.*-macos-x86_64\.dmg$/.test(n)) ??
    macUniversalDmg;

  const winUpdaterAsset = findFirstMatching(
    entries,
    (n) => (n.endsWith(".nsis.zip") || n.endsWith("_x64-setup.exe")) && fs.existsSync(path.join(assetsDir, `${n}.sig`)),
  );
  const winInstaller =
    findFirstMatching(entries, (n) => n.endsWith("_x64-setup.exe")) ??
    findFirstMatching(entries, (n) => n.endsWith(".msi"));

  const linuxUpdaterAsset = findFirstMatching(
    entries,
    (n) => n.endsWith(".AppImage.tar.gz") && !n.endsWith(".sig"),
  );
  const linuxInstaller =
    findFirstMatching(entries, (n) => n.endsWith("_amd64.deb")) ??
    findFirstMatching(entries, (n) => n.endsWith(".rpm"));

  const platforms = {};
  const darwinArm = makePlatformEntry(macUpdaterTar, macArmDmg);
  const darwinX64 = makePlatformEntry(macUpdaterTar, macX64Dmg);
  const darwinUni = makePlatformEntry(macUpdaterTar, macUniversalDmg ?? macArmDmg);
  const winX64 = makePlatformEntry(winUpdaterAsset, winInstaller);
  const linuxX64 = makePlatformEntry(linuxUpdaterAsset, linuxInstaller);

  if (darwinArm) platforms["darwin-aarch64"] = darwinArm;
  if (darwinX64) platforms["darwin-x86_64"] = darwinX64;
  if (darwinUni) platforms["darwin-universal"] = darwinUni;
  if (winX64) platforms["windows-x86_64"] = winX64;
  if (linuxX64) platforms["linux-x86_64"] = linuxX64;

  if (Object.keys(platforms).length === 0) {
    throw new Error(`No desktop platform bundles found in '${assetsDir}' to populate latest.json`);
  }

  return {
    version: cleanVer,
    notes: notes ?? `AutoCompare ${releaseTag} — release notes: ${releasePageUrl}`,
    pub_date: pubDate,
    release_url: releasePageUrl,
    platforms,
  };
}

function parseArgs(argv) {
  const opts = {
    assetsDir: null,
    version: null,
    tag: null,
    repo: DEFAULT_REPO,
    notes: null,
    out: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--assets-dir") {
      opts.assetsDir = path.resolve(argv[i + 1] ?? "");
      i += 1;
    } else if (a === "--version") {
      opts.version = argv[i + 1] ?? null;
      i += 1;
    } else if (a === "--tag") {
      opts.tag = argv[i + 1] ?? null;
      i += 1;
    } else if (a === "--repo") {
      opts.repo = argv[i + 1] ?? DEFAULT_REPO;
      i += 1;
    } else if (a === "--notes") {
      opts.notes = argv[i + 1] ?? null;
      i += 1;
    } else if (a === "--out") {
      opts.out = path.resolve(argv[i + 1] ?? "");
      i += 1;
    } else {
      throw new Error(`Unknown option: ${a}`);
    }
  }
  if (!opts.assetsDir || !opts.version || !opts.out) {
    throw new Error(
      "Usage: node scripts/generate-updater-manifest.mjs --assets-dir <dir> --version <X.Y.Z> [--tag vX.Y.Z] [--repo owner/name] --out <latest.json>",
    );
  }
  return opts;
}

const isDirectRun =
  process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isDirectRun) {
  const opts = parseArgs(process.argv.slice(2));
  const manifest = buildUpdaterManifest({
    assetsDir: opts.assetsDir,
    version: opts.version,
    tag: opts.tag,
    repoSlug: opts.repo,
    notes: opts.notes,
  });
  fs.mkdirSync(path.dirname(opts.out), { recursive: true });
  fs.writeFileSync(opts.out, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(
    `Generated ${opts.out} for v${manifest.version} (${Object.keys(manifest.platforms).join(", ")})`,
  );
}
