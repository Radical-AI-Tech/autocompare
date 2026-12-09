import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  GITHUB_REPO_URL,
  isTauriDesktopRuntime,
  isValidExternalHttpsUrl,
  openExternalLink,
} from "../utils/externalLinks.ts";

describe("External GitHub link & Free & Open Source badge helper", () => {
  it("points GITHUB_REPO_URL to Radical-AI-Tech/autocompare over HTTPS", () => {
    assert.ok(GITHUB_REPO_URL.startsWith("https://"));
    assert.ok(GITHUB_REPO_URL.endsWith("/Radical-AI-Tech/autocompare"));
    assert.equal(isValidExternalHttpsUrl(GITHUB_REPO_URL), true);
  });

  it("rejects non-https, empty-host, and whitespace/control-char URLs", () => {
    assert.equal(isValidExternalHttpsUrl("javascript:alert(1)"), false);
    assert.equal(isValidExternalHttpsUrl("file:///etc/passwd"), false);
    assert.equal(isValidExternalHttpsUrl("https://"), false);
    assert.equal(isValidExternalHttpsUrl(`${GITHUB_REPO_URL} bad`), false);
  });

  it("leaves native browser <a target=_blank> navigation intact outside Tauri", () => {
    let prevented = false;
    let called = false;
    const handled = openExternalLink(
      GITHUB_REPO_URL,
      {
        button: 0,
        preventDefault() {
          prevented = true;
        },
      },
      {
        win: {},
        invokeFn: async () => {
          called = true;
        },
      },
    );
    assert.equal(isTauriDesktopRuntime({}), false);
    assert.equal(handled, false);
    assert.equal(prevented, false);
    assert.equal(called, false);
  });

  it("intercepts left-click inside Tauri runtime and invokes open_external_url", () => {
    let prevented = false;
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    const tauriWin = { __TAURI_INTERNALS__: {} };
    const handled = openExternalLink(
      GITHUB_REPO_URL,
      {
        button: 0,
        preventDefault() {
          prevented = true;
        },
      },
      {
        win: tauriWin,
        invokeFn: async (cmd, args) => {
          calls.push({ cmd, args });
        },
      },
    );
    assert.equal(isTauriDesktopRuntime(tauriWin), true);
    assert.equal(handled, true);
    assert.equal(prevented, true);
    assert.equal(calls.length, 1);
    assert.equal(calls[0]?.cmd, "open_external_url");
    assert.equal(calls[0]?.args?.["url"], GITHUB_REPO_URL);
  });
});
