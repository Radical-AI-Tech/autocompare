#!/usr/bin/env node
/**
 * Deterministic Homebrew Cask generator/updater for AutoCompare (`Casks/autocompare.rb`).
 *
 * Usage:
 *   node scripts/update-homebrew-cask.mjs --version 1.1.1 [--sha256 <64-hex|:no_check>] [--out Casks/autocompare.rb]
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, "..");
const GH_HOST = "github.com";
const DEFAULT_REPO = "Radical-AI-Tech/autocompare";
const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const SHA256_RE = /^[0-9a-f]{64}$/i;

export function normalizeCaskVersion(raw) {
  const cleaned = String(raw ?? "").trim().replace(/^v/, "");
  if (!SEMVER_RE.test(cleaned)) {
    throw new Error(`Invalid cask version '${raw}'. Expected X.Y.Z.`);
  }
  return cleaned;
}

export function normalizeCaskSha256(raw) {
  if (!raw || raw === ":no_check" || raw === "no_check") {
    return ":no_check";
  }
  const cleaned = String(raw).trim().toLowerCase();
  if (!SHA256_RE.test(cleaned)) {
    throw new Error(`Invalid SHA-256 digest '${raw}'. Expected 64 hex chars or :no_check.`);
  }
  return `"${cleaned}"`;
}

export function renderHomebrewCask({
  version,
  sha256 = ":no_check",
  repoSlug = DEFAULT_REPO,
}) {
  const ver = normalizeCaskVersion(version);
  const shaLiteral = normalizeCaskSha256(sha256);
  const baseUrl = `https://${GH_HOST}/${repoSlug}`;
  const interpolatedVer = "#{version}";
  const interpolatedAppdir = "#{appdir}";

  return [
    `cask "autocompare" do`,
    `  version "${ver}"`,
    `  sha256 ${shaLiteral}`,
    ``,
    `  url "${baseUrl}/releases/download/v${interpolatedVer}/AutoCompare-${interpolatedVer}-macos-universal.dmg"`,
    `  name "AutoCompare"`,
    `  desc "Side-by-side text, folder, archive, table, hex, 3-way merge, and media comparison"`,
    `  homepage "${baseUrl}"`,
    ``,
    `  livecheck do`,
    `    url :url`,
    `    strategy :github_latest`,
    `  end`,
    ``,
    `  depends_on macos: ">= :ventura"`,
    ``,
    `  app "AutoCompare.app"`,
    `  binary "${interpolatedAppdir}/AutoCompare.app/Contents/MacOS/autocompare-desktop", target: "autocompare-desktop"`,
    ``,
    `  zap trash: [`,
    `    "~/Library/Application Support/autocompare",`,
    `    "~/Library/Application Support/com.autocompare.desktop",`,
    `    "~/Library/Caches/com.autocompare.desktop",`,
    `    "~/Library/Preferences/com.autocompare.desktop.plist",`,
    `    "~/Library/Saved Application State/com.autocompare.desktop.savedState",`,
    `  ]`,
    `end`,
    ``,
  ].join("\n");
}

export function extractExistingCaskSha256(raw) {
  const hexMatch = String(raw ?? "").match(/^\s*sha256\s+"([0-9a-fA-F]{64})"/m);
  if (hexMatch?.[1]) {
    return hexMatch[1].toLowerCase();
  }
  return ":no_check";
}

function parseArgs(argv) {
  const opts = {
    version: null,
    sha256: ":no_check",
    repo: DEFAULT_REPO,
    out: path.join(REPO_ROOT, "Casks", "autocompare.rb"),
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--version") {
      opts.version = argv[i + 1] ?? null;
      i += 1;
    } else if (a.startsWith("--version=")) {
      opts.version = a.slice("--version=".length);
    } else if (a === "--sha256") {
      opts.sha256 = argv[i + 1] ?? ":no_check";
      i += 1;
    } else if (a.startsWith("--sha256=")) {
      opts.sha256 = a.slice("--sha256=".length);
    } else if (a === "--repo") {
      opts.repo = argv[i + 1] ?? DEFAULT_REPO;
      i += 1;
    } else if (a === "--out") {
      opts.out = path.resolve(argv[i + 1] ?? opts.out);
      i += 1;
    } else if (a.startsWith("--out=")) {
      opts.out = path.resolve(a.slice("--out=".length));
    } else {
      throw new Error(`Unknown option: ${a}`);
    }
  }
  if (!opts.version) {
    throw new Error("Missing required --version <X.Y.Z>");
  }
  return opts;
}

const isDirectRun =
  process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isDirectRun) {
  const opts = parseArgs(process.argv.slice(2));
  const content = renderHomebrewCask({
    version: opts.version,
    sha256: opts.sha256,
    repoSlug: opts.repo,
  });
  fs.mkdirSync(path.dirname(opts.out), { recursive: true });
  fs.writeFileSync(opts.out, content, "utf8");
  console.log(`Wrote Homebrew Cask: ${opts.out} (version=${normalizeCaskVersion(opts.version)})`);
}
