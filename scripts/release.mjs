#!/usr/bin/env node
/**
 * AutoCompare Single-Source Release & README Synchronizer (`scripts/release.mjs`).
 *
 * Keeps all versioned manifests AND `README.md` download section in strict lockstep
 * so GitHub Releases, Tauri desktop installers, CLI tarballs, Snap, and documentation
 * never drift out of sync.
 *
 * Usage:
 *   node scripts/release.mjs <version|vTag>              # Sync all manifests, Cargo.lock & README.md
 *   node scripts/release.mjs --check [--expect-tag vX]   # CI gate: fail if any manifest or README drifts
 *   node scripts/release.mjs <version> --commit          # Sync + run preflight + create Conventional Commit
 *   node scripts/release.mjs <version> --commit --tag    # Sync, commit & create annotated git tag vX.Y.Z
 *   node scripts/release.mjs --verify-remote [vTag]      # Validate live non-draft GitHub Release via `gh` CLI
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { extractExistingCaskSha256, renderHomebrewCask } from "./update-homebrew-cask.mjs";

export const REPO_SLUG = "Radical-AI-Tech/autocompare";
export const DOWNLOADS_START = "<!-- RELEASE_DOWNLOADS:START -->";
export const DOWNLOADS_END = "<!-- RELEASE_DOWNLOADS:END -->";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(SCRIPT_DIR, "..");

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;

export function normalizeVersion(raw) {
  const cleaned = String(raw ?? "").trim().replace(/^v/, "");
  if (!SEMVER_RE.test(cleaned)) {
    throw new Error(
      `Invalid semantic version '${raw}'. Expected X.Y.Z or vX.Y.Z (for example: 1.0.0 or v1.0.0-rc.1).`,
    );
  }
  return cleaned;
}

export function renderDownloadsBlock(version) {
  const tag = `v${version}`;
  const relTagPath = `../../releases/tag/${tag}`;
  const relLatestPath = `../../releases/latest`;
  return [
    DOWNLOADS_START,
    `Current version: **[${tag}](${relTagPath})** · **[Latest release](${relLatestPath})**`,
    ``,
    `| Platform | Release Asset (\`${tag}\`) | Notes |`,
    `| :--- | :--- | :--- |`,
    `| **macOS (Universal)** | \`AutoCompare-${version}-macos-universal.dmg\` | Apple Silicon + Intel; drag to \`/Applications\` (see unsigned-build note below) |`,
    `| **macOS (Homebrew Cask)** | \`brew install --cask radical-ai-tech/tap/autocompare\` | Auto-updated Homebrew Cask (\`Casks/autocompare.rb\`) |`,
    `| **Windows (x64)** | \`AutoCompare_${version}_x64-setup.exe\` · \`AutoCompare_${version}_x64_en-US.msi\` | NSIS & WiX MSI installers |`,
    `| **Linux (x64)** | \`AutoCompare_${version}_amd64.deb\` · \`AutoCompare-${version}-1.x86_64.rpm\` | Debian/Ubuntu \`.deb\` & Fedora/RHEL \`.rpm\` |`,
    `| **Linux Snap (experimental)** | \`autocompare_${version}_amd64.snap\` | \`core24\` GNOME snap (attached when the Snap build passes) |`,
    `| **Headless CLI (\`autocompare\`)** | \`autocompare-cli-${tag}-universal-apple-darwin.tar.gz\` · \`autocompare-cli-${tag}-x86_64-unknown-linux-gnu.tar.gz\` · \`autocompare-cli-${tag}-x86_64-pc-windows-msvc.zip\` | Standalone CLI + \`autocompare web\` server |`,
    `| **Wasm OPFS \`redb\` Bundle** | \`autocompare-store-redb-wasm-${tag}.tar.gz\` | Prebuilt \`wasm32-unknown-unknown\` + \`wasm-bindgen\` worker bundle |`,
    `| **OTA Updater & Checksums** | \`latest.json\` · \`SHA256SUMS.txt\` | Tauri v2 in-app OTA updater manifest & unified SHA-256 checksums |`,
    ``,
    `> **macOS unsigned builds:** when the release is not Developer ID signed/notarized, Gatekeeper blocks the first launch.`,
    `> Open it via **System Settings → Privacy & Security → Open Anyway**, or run \`xattr -dr com.apple.quarantine /Applications/AutoCompare.app\`.`,
    DOWNLOADS_END,
  ].join("\n");
}

function replaceMarkerSection(content, startMarker, endMarker, replacement, fileLabel) {
  const startIdx = content.indexOf(startMarker);
  const endIdx = content.indexOf(endMarker);
  if (startIdx === -1 || endIdx === -1 || endIdx < startIdx) {
    throw new Error(
      `${fileLabel} is missing required markers '${startMarker}' ... '${endMarker}'.`,
    );
  }
  const afterEnd = endIdx + endMarker.length;
  return content.slice(0, startIdx) + replacement + content.slice(afterEnd);
}

export function readWorkspaceCargoVersion(rootDir = REPO_ROOT) {
  const cargoToml = fs.readFileSync(path.join(rootDir, "Cargo.toml"), "utf8");
  const match = cargoToml.match(/^\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
  if (!match?.[1]) {
    throw new Error("Could not locate [workspace.package] version in Cargo.toml");
  }
  return match[1];
}

function updateRootCargoToml(raw, version) {
  return raw.replace(
    /(\[workspace\.package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m,
    `$1${version}$3`,
  );
}

function updateSrcTauriCargoToml(raw, version) {
  return raw.replace(
    /^(autocompare-[a-z0-9-]+\s*=\s*\{\s*version\s*=\s*")([^"]+)(")/gm,
    `$1${version}$3`,
  );
}

function updateJsonVersion(raw, version, updatePackagesRoot = false) {
  const parsed = JSON.parse(raw);
  parsed.version = version;
  if (updatePackagesRoot && parsed.packages && parsed.packages[""]) {
    parsed.packages[""].version = version;
  }
  return `${JSON.stringify(parsed, null, 2)}\n`;
}

function updateTsAppVersion(raw, version) {
  return raw.replace(
    /(export const APP_VERSION\s*=\s*")([^"]+)(";)/,
    `$1${version}$3`,
  );
}

function updateSnapcraftYaml(raw, version) {
  return raw.replace(/^(version:\s*['"]?)([^'"\n]+)(['"]?)/m, `$1${version}$3`);
}

export function updateReadmeContent(raw, version) {
  return replaceMarkerSection(
    raw,
    DOWNLOADS_START,
    DOWNLOADS_END,
    renderDownloadsBlock(version),
    "README.md",
  );
}

const WORKSPACE_CRATE_NAMES = new Set([
  "autocompare-cli",
  "autocompare-comparator-api",
  "autocompare-compare",
  "autocompare-desktop",
  "autocompare-diff",
  "autocompare-evidence",
  "autocompare-format-api",
  "autocompare-grammar-api",
  "autocompare-reports",
  "autocompare-server",
  "autocompare-sessions",
  "autocompare-store-api",
  "autocompare-store-redb",
  "autocompare-vfs",
  "autocompare-vfs-api",
]);

function updateCargoLockWorkspaceVersions(raw, version) {
  const blocks = raw.split("[[package]]");
  if (blocks.length <= 1) return raw;
  const updated = blocks.map((block, idx) => {
    if (idx === 0) return block;
    const nameMatch = block.match(/^\s*name\s*=\s*"([^"]+)"/m);
    const hasRegistrySource = /^\s*source\s*=/m.test(block);
    if (nameMatch?.[1] && WORKSPACE_CRATE_NAMES.has(nameMatch[1]) && !hasRegistrySource) {
      return block.replace(/^(\s*version\s*=\s*")([^"]+)(")/m, `$1${version}$3`);
    }
    return block;
  });
  return updated.join("[[package]]");
}

function buildTargetFiles(rootDir, version) {
  const specs = [
    {
      relPath: "Cargo.toml",
      transform: (raw) => updateRootCargoToml(raw, version),
    },
    {
      relPath: "Cargo.lock",
      transform: (raw) => updateCargoLockWorkspaceVersions(raw, version),
    },
    {
      relPath: "apps/desktop/src-tauri/Cargo.toml",
      transform: (raw) => updateSrcTauriCargoToml(raw, version),
    },
    {
      relPath: "apps/desktop/src-tauri/tauri.conf.json",
      transform: (raw) => updateJsonVersion(raw, version, false),
    },
    {
      relPath: "apps/desktop/package.json",
      transform: (raw) => updateJsonVersion(raw, version, false),
    },
    {
      relPath: "apps/desktop/package-lock.json",
      transform: (raw) => updateJsonVersion(raw, version, true),
    },
    {
      relPath: "apps/desktop/src/v2/version.ts",
      transform: (raw) => updateTsAppVersion(raw, version),
    },
    {
      relPath: "snap/snapcraft.yaml",
      transform: (raw) => updateSnapcraftYaml(raw, version),
    },
    {
      relPath: "Casks/autocompare.rb",
      transform: (raw) => {
        const prevVerMatch = raw.match(/^\s*version\s+"([^"]+)"/m);
        const sameVersion = prevVerMatch?.[1] === version;
        const sha256 = sameVersion ? extractExistingCaskSha256(raw) : ":no_check";
        return renderHomebrewCask({ version, sha256, repoSlug: REPO_SLUG });
      },
    },
    {
      relPath: "README.md",
      transform: (raw) => updateReadmeContent(raw, version),
    },
  ];

  return specs.map((spec) => {
    const absPath = path.join(rootDir, spec.relPath);
    const current = fs.readFileSync(absPath, "utf8");
    const expected = spec.transform(current);
    return {
      relPath: spec.relPath,
      absPath,
      current,
      expected,
      changed: current !== expected,
    };
  });
}

export function verifyRepoVersionSync(rootDir = REPO_ROOT, expectTag = null) {
  const version = readWorkspaceCargoVersion(rootDir);
  const drifts = [];

  if (expectTag) {
    const normalizedTagVer = normalizeVersion(expectTag);
    if (normalizedTagVer !== version) {
      drifts.push(
        `Git tag '${expectTag}' (${normalizedTagVer}) does not match Cargo.toml version '${version}'`,
      );
    }
  }

  for (const item of buildTargetFiles(rootDir, version)) {
    if (item.changed) {
      drifts.push(`${item.relPath} is out of sync with version ${version}`);
    }
  }

  return {
    ok: drifts.length === 0,
    version,
    tag: `v${version}`,
    drifts,
  };
}

export function syncRepoVersion(rawVersion, rootDir = REPO_ROOT) {
  const version = normalizeVersion(rawVersion);
  const items = buildTargetFiles(rootDir, version);
  const touched = [];
  for (const item of items) {
    if (item.changed) {
      fs.writeFileSync(item.absPath, item.expected, "utf8");
      touched.push(item.relPath);
    }
  }
  return {
    version,
    tag: `v${version}`,
    touched,
    allPaths: items.map((i) => i.relPath),
  };
}

function runCmd(bin, args, opts = {}) {
  return execFileSync(bin, args, {
    cwd: REPO_ROOT,
    stdio: opts.capture ? ["ignore", "pipe", "pipe"] : "inherit",
    encoding: "utf8",
    ...opts,
  });
}

export function verifyRemoteGitHubRelease(rawTag = null) {
  const version = rawTag ? normalizeVersion(rawTag) : readWorkspaceCargoVersion(REPO_ROOT);
  const tag = `v${version}`;
  const jsonRaw = runCmd(
    "gh",
    [
      "release",
      "view",
      tag,
      "-R",
      REPO_SLUG,
      "--json",
      "tagName,name,isDraft,isPrerelease,url,assets",
    ],
    { capture: true },
  );
  const rel = JSON.parse(jsonRaw);
  if (rel.isDraft) {
    throw new Error(`GitHub Release ${tag} is still marked as DRAFT (${rel.url})`);
  }
  const assetNames = (rel.assets ?? []).map((a) => a.name);
  const requiredPredicates = [
    ["macOS DMG", (n) => n.endsWith(".dmg")],
    ["Windows installer (.exe/.msi)", (n) => n.endsWith(".exe") || n.endsWith(".msi")],
    ["Linux package (.deb/.rpm)", (n) => n.endsWith(".deb") || n.endsWith(".rpm")],
    ["Standalone CLI archive", (n) => n.startsWith("autocompare-cli-")],
    ["Wasm OPFS redb archive", (n) => n.startsWith("autocompare-store-redb-wasm-")],
    ["OTA updater manifest (latest.json)", (n) => n === "latest.json"],
    ["SHA256SUMS.txt", (n) => n === "SHA256SUMS.txt"],
  ];
  const missing = requiredPredicates
    .filter(([, pred]) => !assetNames.some(pred))
    .map(([label]) => label);
  if (missing.length > 0) {
    throw new Error(
      `GitHub Release ${tag} is missing expected assets: ${missing.join(", ")}\nPresent: ${assetNames.join(", ")}`,
    );
  }
  return {
    tag,
    url: rel.url,
    assets: assetNames,
  };
}

function printUsage() {
  console.log(`Usage:
  node scripts/release.mjs <version|vTag> [--commit] [--tag] [--push] [--watch]
  node scripts/release.mjs --check [--expect-tag <vTag>]
  node scripts/release.mjs --verify-remote [vTag]`);
}

function parseCliArgs(argv) {
  const opts = {
    versionArg: null,
    check: false,
    expectTag: null,
    verifyRemote: false,
    commit: false,
    tag: false,
    push: false,
    watch: false,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "-h" || arg === "--help") opts.help = true;
    else if (arg === "--check") opts.check = true;
    else if (arg === "--expect-tag") {
      opts.expectTag = argv[i + 1] ?? null;
      i += 1;
    } else if (arg.startsWith("--expect-tag=")) {
      opts.expectTag = arg.slice("--expect-tag=".length);
    } else if (arg === "--verify-remote") opts.verifyRemote = true;
    else if (arg === "--commit") opts.commit = true;
    else if (arg === "--tag") opts.tag = true;
    else if (arg === "--push") opts.push = true;
    else if (arg === "--watch") opts.watch = true;
    else if (!arg.startsWith("-") && !opts.versionArg) opts.versionArg = arg;
    else throw new Error(`Unknown option: ${arg}`);
  }
  return opts;
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  if (opts.help) {
    printUsage();
    return;
  }

  if (opts.verifyRemote) {
    const res = verifyRemoteGitHubRelease(opts.versionArg);
    console.log(`RELEASE_PUBLISHED_OK: ${res.tag} -> ${res.url}`);
    for (const name of res.assets) {
      console.log(`  - ${name}`);
    }
    return;
  }

  if (opts.check) {
    const status = verifyRepoVersionSync(REPO_ROOT, opts.expectTag);
    if (!status.ok) {
      console.error("RELEASE_SYNC_DRIFT:");
      for (const d of status.drifts) {
        console.error(`  - ${d}`);
      }
      console.error(
        `\nFix automatically by running: node scripts/release.mjs ${opts.expectTag ?? status.version}`,
      );
      process.exit(1);
    }
    console.log(
      `RELEASE_SYNC_OK: ${status.tag} (Cargo.toml, tauri.conf.json, package.json, snapcraft.yaml, version.ts, and README.md in sync)`,
    );
    return;
  }

  if (!opts.versionArg) {
    printUsage();
    process.exit(1);
  }

  const syncRes = syncRepoVersion(opts.versionArg, REPO_ROOT);
  const checkAfter = verifyRepoVersionSync(REPO_ROOT, syncRes.tag);
  if (!checkAfter.ok) {
    throw new Error(`Post-sync check failed: ${checkAfter.drifts.join("; ")}`);
  }

  console.log(
    `Synced ${syncRes.tag} (${syncRes.touched.length} file(s) updated: ${
      syncRes.touched.length > 0 ? syncRes.touched.join(", ") : "already up to date"
    })`,
  );

  if (opts.commit) {
    console.log("==> Running release preflight checks (layers, secrets, frontend unit tests)...");
    runCmd("cargo", ["run", "--offline", "-p", "xtask", "--", "layers"]);
    runCmd("cargo", ["run", "--offline", "-p", "xtask", "--", "secrets"]);
    runCmd("npm", ["--prefix", "apps/desktop", "test"]);

    if (syncRes.touched.length > 0) {
      runCmd("git", ["add", ...syncRes.allPaths]);
      runCmd("git", ["commit", "-m", `chore(release): prepare ${syncRes.tag} and sync README`]);
    } else {
      console.log("No manifest changes to commit.");
    }
  }

  if (opts.tag) {
    const dirty = runCmd("git", ["status", "--porcelain"], { capture: true }).trim();
    if (dirty.length > 0) {
      throw new Error(
        `Refusing to tag ${syncRes.tag} on a dirty working tree. Pass --commit or commit changes first.\n${dirty}`,
      );
    }
    runCmd("git", ["tag", "-f", "-a", syncRes.tag, "-m", `AutoCompare ${syncRes.tag}`]);
    console.log(`Tagged ${syncRes.tag} at HEAD.`);
  }

  if (opts.push) {
    runCmd("git", ["push", "origin", "main"]);
    if (opts.tag) {
      runCmd("git", ["push", "-f", "origin", syncRes.tag]);
    }
  }

  if (opts.watch) {
    console.log(`==> Waiting for Release Cross-Platform workflow for ${syncRes.tag}...`);
    const listJson = runCmd(
      "gh",
      [
        "run",
        "list",
        "-R",
        REPO_SLUG,
        "--workflow",
        "release-cross-platform.yml",
        "--limit",
        "1",
        "--json",
        "databaseId",
      ],
      { capture: true },
    );
    const runs = JSON.parse(listJson);
    const runId = runs[0]?.databaseId;
    if (!runId) {
      throw new Error("Could not find a recent release-cross-platform.yml run via gh CLI.");
    }
    runCmd("gh", ["run", "watch", String(runId), "-R", REPO_SLUG, "--exit-status"]);
    const verified = verifyRemoteGitHubRelease(syncRes.tag);
    console.log(`RELEASE_PUBLISHED_OK: ${verified.tag} -> ${verified.url}`);
  }
}

const isDirectRun =
  process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isDirectRun) {
  try {
    main();
  } catch (err) {
    console.error(`ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}
