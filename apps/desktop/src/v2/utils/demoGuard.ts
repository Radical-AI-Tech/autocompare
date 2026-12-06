import { PREF_DESCRIPTORS, readPrefRaw } from "./prefsStoreBridge.ts";

/**
 * Safe demo-fallback guard for installed desktop builds.
 *
 * When a user opens a blank comparison tab (`!left && !right`), dev/mock runs
 * can load committed fixture paths, but a packaged `.app`/`.dmg` has no
 * `tools/parity-harness/fixtures/` directory on disk. Instead of surfacing a
 * red "path not found" error on first open, views treat missing demo fixtures
 * as an honest empty state prompting the user to pick two paths.
 */
export function isMissingFixtureError(err: unknown): boolean {
  const msg = (err instanceof Error ? err.message : String(err)).toLowerCase();
  return (
    msg.includes("not found") ||
    msg.includes("no such file") ||
    msg.includes("os error 2") ||
    msg.includes("missing") ||
    msg.includes("must not be empty")
  );
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window || "__TAURI__" in window)
  );
}

/**
 * Whether an empty comparison tab (`!left && !right`) should auto-load bundled
 * demo/default fixtures.
 *
 * - Explicit `"1"` in Preferences ("Load sessions with defaults") -> `true`
 * - Explicit `"0"` in Preferences -> `false`
 * - Unset (`null`) -> `false` in the real Tauri desktop app, `true` in standalone
 *   browser/Playwright preview mode where no native file picker exists.
 */
export function shouldLoadSessionDefaults(): boolean {
  const raw = readPrefRaw(PREF_DESCRIPTORS.demoMode);
  if (raw === "1") return true;
  if (raw === "0") return false;
  return !isTauriRuntime();
}
