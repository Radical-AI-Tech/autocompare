import { invoke } from "./client.ts";
import { APP_VERSION } from "../v2/version.ts";

const GH_HOST = "github.com";
const GH_API_HOST = "api.github.com";
const REPO_SLUG = "Radical-AI-Tech/autocompare";

export const UPDATER_LATEST_JSON_ENDPOINT = `https://${GH_HOST}/${REPO_SLUG}/releases/latest/download/latest.json`;
export const GITHUB_LATEST_RELEASE_API = `https://${GH_API_HOST}/repos/${REPO_SLUG}/releases/latest`;

export interface UpdateCheckReport {
  readonly currentVersion: string;
  readonly latestVersion: string;
  readonly updateAvailable: boolean;
  readonly pubDate: string;
  readonly notes: string;
  readonly platform: string;
  readonly downloadUrl: string;
  readonly sha256: string;
  readonly signed: boolean;
  readonly releaseUrl: string;
  readonly endpointUrl: string;
}

export interface Sha256VerifyReport {
  readonly path: string;
  readonly expectedSha256: string;
  readonly actualSha256: string;
  readonly verified: boolean;
}

export interface GitHubReleaseAssetPayload {
  readonly name?: string;
  readonly browser_download_url?: string;
  readonly digest?: string | null;
}

export interface GitHubReleaseApiPayload {
  readonly tag_name?: string;
  readonly html_url?: string;
  readonly published_at?: string;
  readonly body?: string | null;
  readonly draft?: boolean;
  readonly assets?: readonly GitHubReleaseAssetPayload[];
}

function stripShaPrefix(digest: string | null | undefined): string {
  if (!digest) return "";
  return digest.trim().replace(/^sha256:/i, "").toLowerCase();
}

/**
 * Converts a GitHub Releases `/releases/latest` payload into a Tauri v2 `latest.json`
 * manifest string so Rust `updater_check` evaluates `semver` and OS/CPU platform targets
 * with one canonical schema.
 */
export function githubReleaseToTauriManifestJson(rel: GitHubReleaseApiPayload): string {
  const version = String(rel.tag_name ?? APP_VERSION).trim().replace(/^v/, "");
  const assets = Array.isArray(rel.assets) ? rel.assets : [];

  const findAsset = (pred: (name: string) => boolean): GitHubReleaseAssetPayload | undefined =>
    assets.find((a) => typeof a.name === "string" && pred(a.name));

  const macDmg =
    findAsset((n) => /^AutoCompare-.*-macos-universal\.dmg$/.test(n)) ??
    findAsset((n) => n.endsWith(".dmg"));
  const macArmDmg =
    findAsset((n) => /^AutoCompare-.*-macos-aarch64\.dmg$/.test(n)) ?? macDmg;
  const macX64Dmg =
    findAsset((n) => /^AutoCompare-.*-macos-x86_64\.dmg$/.test(n)) ?? macDmg;
  const winInstaller =
    findAsset((n) => n.endsWith("_x64-setup.exe")) ?? findAsset((n) => n.endsWith(".msi"));
  const linuxInstaller =
    findAsset((n) => n.endsWith("_amd64.deb")) ?? findAsset((n) => n.endsWith(".rpm"));

  const toEntry = (asset: GitHubReleaseAssetPayload | undefined) => {
    if (!asset?.browser_download_url) return undefined;
    const sha = stripShaPrefix(asset.digest);
    return {
      url: asset.browser_download_url,
      signature: "",
      sha256: sha,
      installer_url: asset.browser_download_url,
      installer_sha256: sha,
    };
  };

  const platforms: Record<string, unknown> = {};
  const armEntry = toEntry(macArmDmg);
  const x64Entry = toEntry(macX64Dmg);
  const uniEntry = toEntry(macDmg);
  const winEntry = toEntry(winInstaller);
  const linEntry = toEntry(linuxInstaller);

  if (armEntry) platforms["darwin-aarch64"] = armEntry;
  if (x64Entry) platforms["darwin-x86_64"] = x64Entry;
  if (uniEntry) platforms["darwin-universal"] = uniEntry;
  if (winEntry) platforms["windows-x86_64"] = winEntry;
  if (linEntry) platforms["linux-x86_64"] = linEntry;

  return JSON.stringify({
    version,
    notes: (rel.body ?? "").trim(),
    pub_date: rel.published_at ?? "",
    release_url:
      rel.html_url ?? `https://${GH_HOST}/${REPO_SLUG}/releases/tag/v${version}`,
    platforms,
  });
}

/**
 * Queries GitHub Releases for the latest published release and evaluates it via
 * native Rust `updater_check` (`semver` + platform resolution).
 */
export async function checkForAppUpdates(opts?: {
  readonly fetchFn?: typeof fetch;
  readonly invokeFn?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}): Promise<UpdateCheckReport> {
  const fetcher = opts?.fetchFn ?? (typeof fetch === "function" ? fetch : undefined);
  const invoker = opts?.invokeFn ?? invoke;

  let manifestJson: string | undefined;
  if (fetcher) {
    const resp = await fetcher(GITHUB_LATEST_RELEASE_API, {
      headers: { Accept: "application/vnd.github+json" },
    });
    if (!resp.ok) {
      throw new Error(`GitHub Releases check returned HTTP ${resp.status}`);
    }
    const payload = (await resp.json()) as GitHubReleaseApiPayload;
    if (payload.draft) {
      throw new Error("Latest GitHub Release is currently a draft");
    }
    manifestJson = githubReleaseToTauriManifestJson(payload);
  }

  return invoker<UpdateCheckReport>("updater_check", {
    manifestJson,
    manifest_json: manifestJson,
  });
}

/** Cryptographically verifies a local downloaded DMG / installer bundle via Rust `sha2::Sha256`. */
export async function verifyDownloadedBundleSha256(
  filePath: string,
  expectedSha256: string,
): Promise<Sha256VerifyReport> {
  return invoke<Sha256VerifyReport>("updater_verify_sha256", {
    filePath,
    file_path: filePath,
    expectedSha256,
    expected_sha256: expectedSha256,
  });
}
