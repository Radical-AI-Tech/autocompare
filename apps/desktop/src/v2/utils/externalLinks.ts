import { invoke } from "../../ipc/client.ts";

const GITHUB_HOST = "github.com";
const GITHUB_SLUG = "Radical-AI-Tech/autocompare";

/** Canonical public GitHub repository URL for AutoCompare. */
export const GITHUB_REPO_URL = `https://${GITHUB_HOST}/${GITHUB_SLUG}`;

export interface ExternalLinkClickEventLike {
  readonly button?: number;
  readonly defaultPrevented?: boolean;
  preventDefault(): void;
}

/** Validates that a target URL is a clean `https://` URL with no whitespace or control chars. */
export function isValidExternalHttpsUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("https://")) return false;
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) return false;
  const rest = trimmed.slice("https://".length);
  const host = rest.split("/")[0] ?? "";
  return host.length > 0 && host.includes(".");
}

/** Detects whether the UI is running inside a native Tauri desktop WebView. */
export function isTauriDesktopRuntime(win?: unknown): boolean {
  const target = (win ?? (typeof window !== "undefined" ? window : undefined)) as
    | Record<string, unknown>
    | undefined;
  if (!target) return false;
  return target["__TAURI_INTERNALS__"] !== undefined || target["__TAURI__"] !== undefined;
}

/**
 * Opens an external `https://` link:
 * - In native Tauri desktop WebViews (macOS DMG `.app`, Windows, Linux), intercepts left-clicks
 *   and delegates to `open_external_url` so the OS default browser opens reliably.
 * - In standard web browsers (GitHub Pages, dev preview, Playwright), leaves native
 *   `<a target="_blank" rel="noopener noreferrer">` behavior intact.
 */
export function openExternalLink(
  url: string,
  event?: ExternalLinkClickEventLike,
  opts?: {
    readonly win?: unknown;
    readonly invokeFn?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  },
): boolean {
  if (!isValidExternalHttpsUrl(url)) {
    event?.preventDefault();
    return false;
  }
  if (event?.defaultPrevented || (event?.button !== undefined && event.button !== 0)) {
    return false;
  }
  if (!isTauriDesktopRuntime(opts?.win)) {
    return false;
  }
  event?.preventDefault();
  const invoker = opts?.invokeFn ?? invoke;
  void invoker("open_external_url", { url }).catch(() => undefined);
  return true;
}
