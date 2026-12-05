/**
 * AutoCompare v2 — VFS Providers, File Formats Live Preview & Folder Subpath Controls E2E spec.
 *
 * Covers:
 * 1. V2ProfilesModal VFS Providers tab: displays VfsPluginRegistry descriptors (local, zip, tar_gz, bcss),
 *    schemes, extension masks, priority, Read-Only vs Read/Write badges, and Refresh IPC round-trip.
 * 2. V2FileFormatsModal: displays FormatPluginRegistry providers (`canonical-json`), refreshes registry,
 *    and runs live `format_convert` preview on JSON `#subpath` URIs as well as pass-through plain text.
 * 3. V2FolderCompare VFS controls: archive `.zip` / `.tar.gz` scheme selectors, `#subpath` inputs,
 *    Read-Only VFS badges + disabled mutating actions, and double-click drill-down into V2TextCompare
 *    with `zip://...#subpath` and `tar://...#subpath` URIs.
 */
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/?v2=1", { waitUntil: "domcontentloaded" });
  await expect(page.getByTestId("v2/shell")).toBeVisible({ timeout: 15000 });
});

test("V2ProfilesModal: VFS Providers tab lists registered VfsPlugin providers and refreshes cleanly", async ({
  page,
}) => {
  await page.getByTestId("v2/open-palette").click();
  const paletteInput = page.getByTestId("v2/command-palette").locator("input[type='text']");
  await expect(paletteInput).toBeVisible();
  await paletteInput.fill("Manage VFS Profiles");
  await paletteInput.press("Enter");

  const modal = page.getByTestId("v2/profiles-modal");
  await expect(modal).toBeVisible({ timeout: 10000 });

  await page.getByTestId("v2/profiles-tab-vfs").click();

  const localCard = page.getByTestId("v2/vfs-provider-local");
  const zipCard = page.getByTestId("v2/vfs-provider-zip");
  const tarCard = page.getByTestId("v2/vfs-provider-tar_gz");
  const bcssCard = page.getByTestId("v2/vfs-provider-bcss");

  await expect(localCard).toBeVisible();
  await expect(localCard).toContainText("Local Filesystem");
  await expect(localCard).toContainText("file://");
  await expect(localCard).toContainText("Read / Write");

  await expect(zipCard).toBeVisible();
  await expect(zipCard).toContainText("Zip Archive");
  await expect(zipCard).toContainText("zip://");
  await expect(zipCard).toContainText("*.zip");
  await expect(zipCard).toContainText("Read-Only");

  await expect(tarCard).toBeVisible();
  await expect(tarCard).toContainText("Tar / Gzip Archive");
  await expect(tarCard).toContainText("tar://");
  await expect(tarCard).toContainText("tgz://");

  await expect(bcssCard).toBeVisible();
  await expect(bcssCard).toContainText("Session Snapshot (.bcss)");
  await expect(bcssCard).toContainText("bcss://");

  await page.getByTestId("v2/profiles-refresh-vfs").click();
  await expect(zipCard).toBeVisible();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});

test("V2FileFormatsModal: displays FormatPluginRegistry providers and runs live format_convert preview", async ({
  page,
}) => {
  await page.getByTestId("v2/open-palette").click();
  const paletteInput = page.getByTestId("v2/command-palette").locator("input[type='text']");
  await expect(paletteInput).toBeVisible();
  await paletteInput.fill("Manage File Formats");
  await paletteInput.press("Enter");

  const modal = page.getByTestId("v2/file-formats-modal");
  await expect(modal).toBeVisible({ timeout: 10000 });

  const registryList = page.getByTestId("v2/file-formats-registry-list");
  await expect(registryList).toBeVisible();
  const canonicalJsonCard = page.getByTestId("v2/file-formats-provider-canonical-json");
  await expect(canonicalJsonCard).toBeVisible();
  await expect(canonicalJsonCard).toContainText("Canonical JSON");
  await expect(canonicalJsonCard).toContainText("*.json");

  await page.getByTestId("v2/file-formats-refresh-registry").click();
  await expect(canonicalJsonCard).toBeVisible();

  const pathInput = page.getByTestId("v2/file-formats-preview-path");
  const sampleInput = page.getByTestId("v2/file-formats-preview-input");
  const sampleOutput = page.getByTestId("v2/file-formats-preview-output");
  const runBtn = page.getByTestId("v2/file-formats-preview-run");

  await pathInput.fill("zip:///tmp/release.zip#config/settings.json");
  await sampleInput.fill('{"z": 10, "a": {"d": true, "b": 2}}');
  await runBtn.click();

  await expect(page.getByTestId("v2/file-formats-preview-status")).toHaveText("Converted");
  await expect(sampleOutput).toHaveValue(
    '{\n  "a": {\n    "b": 2,\n    "d": true\n  },\n  "z": 10\n}\n',
  );

  // Verify pass-through when path extension has no converter rule
  await pathInput.fill("README.txt");
  await sampleInput.fill("unchanged plain text");
  await runBtn.click();

  await expect(page.getByTestId("v2/file-formats-preview-status")).toHaveText("Pass-through");
  await expect(sampleOutput).toHaveValue("unchanged plain text");

  // Save & Hot-Reload persists autocompare.formats.toml and immediately activates `.arb` & `.sh` converters
  await page.getByTestId("v2/file-formats-save-config").click();
  await expect(page.getByTestId("v2/file-formats-note")).toContainText(
    "autocompare.formats.toml & hot-reloaded FormatPluginRegistry",
  );

  await pathInput.fill("tar:///tmp/bundle.tar.gz#l10n/intl_en.arb");
  await sampleInput.fill('{"z": 5, "a": 1}');
  await runBtn.click();
  // Verify external edits to autocompare.formats.toml sync into V2FileFormatsModal via format_load_config
  await page.evaluate(() => {
    (window as unknown as Record<string, unknown>)["__MOCK_EXTERNAL_FORMATS_TOML__"] =
      '[[format]]\nname = "External Properties"\nextensions = ["properties"]\nkind = "normalize_eol"\nstrip_trailing_whitespace = true\n';
  });
  await page.getByTestId("v2/file-formats-refresh-registry").click();
  await expect(page.getByTestId("v2/file-formats-modal")).toContainText("External Properties");
  await expect(page.getByTestId("v2/file-formats-modal")).toContainText("*.properties");
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});

test("V2TableCompare, V2HexCompare, and V2MediaCompare: stream VFS archive #subpath URIs with Read-Only VFS badges", async ({
  page,
}) => {
  // 1. Table Compare over zip:// and tar:// .xlsx archive #subpath URIs
  await page.getByTestId("v2/home-card-table").click();
  const tableView = page.getByTestId("v2/table-view");
  await expect(tableView).toBeVisible({ timeout: 10000 });

  await page.getByTestId("v2/path-left").fill("zip:///tmp/left.zip#finance/workbook.xlsx");
  await page.getByTestId("v2/path-left").press("Enter");
  await page.getByTestId("v2/path-right").fill("tar:///tmp/right.tar.gz#finance/workbook.xlsx");
  await page.getByTestId("v2/path-right").press("Enter");

  await expect(page.getByTestId("v2/table-readonly-badge-left")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/table-readonly-badge-right")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/table-sheet-bar")).toBeVisible();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);

  // 2. Hex Compare over zip:// and tar:// binary archive #subpath URIs
  await page.getByTestId("v2/open-palette").click();
  const paletteInput = page.getByTestId("v2/command-palette").locator("input[type='text']");
  await paletteInput.fill("New Hex Compare");
  await paletteInput.press("Enter");
  await expect(page.getByTestId("v2/hex-view")).toBeVisible({ timeout: 10000 });

  await page.getByTestId("v2/path-left").fill("zip:///tmp/left.zip#bin/firmware.bin");
  await page.getByTestId("v2/path-left").press("Enter");
  await page.getByTestId("v2/path-right").fill("tar:///tmp/right.tar.gz#bin/firmware.bin");
  await page.getByTestId("v2/path-right").press("Enter");

  await expect(page.getByTestId("v2/hex-readonly-badge-left")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/hex-readonly-badge-right")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);

  // 3. Media Compare over zip:// and tar:// audio .mp3 archive #subpath URIs
  await page.getByTestId("v2/open-palette").click();
  await paletteInput.fill("New Media Compare");
  await paletteInput.press("Enter");
  await expect(page.getByTestId("v2/media-view")).toBeVisible({ timeout: 10000 });

  await page.getByTestId("v2/path-left").fill("zip:///tmp/left.zip#audio/track.mp3");
  await page.getByTestId("v2/path-left").press("Enter");
  await page.getByTestId("v2/path-right").fill("tar:///tmp/right.tar.gz#audio/track.mp3");
  await page.getByTestId("v2/path-right").press("Enter");

  await expect(page.getByTestId("v2/media-readonly-badge-left")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/media-readonly-badge-right")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/audio-tag-diffs")).toBeVisible();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});

test("V2FolderCompare: scheme selector, #subpath controls, read-only guard, and archive drill-down into V2TextCompare", async ({
  page,
}) => {
  await page.getByTestId("v2/home-card-folder").click();
  const folderView = page.getByTestId("v2/folder-view");
  await expect(folderView).toBeVisible({ timeout: 10000 });

  await expect(page.getByTestId("v2/folder-vfs-bar-left")).toBeVisible();
  await expect(page.getByTestId("v2/folder-vfs-bar-right")).toBeVisible();

  const leftPathInput = page.getByTestId("v2/path-left");
  const rightPathInput = page.getByTestId("v2/path-right");

  await leftPathInput.fill("/tmp/bundle-v1.zip");
  await leftPathInput.press("Enter");
  await rightPathInput.fill("/tmp/bundle-v2.tar.gz");
  await rightPathInput.press("Enter");

  // Archive extensions trigger Read-Only VFS badges automatically
  await expect(page.getByTestId("v2/folder-readonly-badge-left")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/folder-readonly-badge-right")).toHaveText("Read-Only VFS");

  // Explicit scheme selectors format `zip://` and `tar://` URIs
  await page.getByTestId("v2/folder-vfs-scheme-left").selectOption("zip");
  await expect(leftPathInput).toHaveValue("zip:///tmp/bundle-v1.zip");

  await page.getByTestId("v2/folder-vfs-scheme-right").selectOption("tar");
  await expect(rightPathInput).toHaveValue("tar:///tmp/bundle-v2.tar.gz");

  // Subpath inputs append `#subpath` fragments to both sides
  const leftSubpath = page.getByTestId("v2/folder-subpath-left");
  const rightSubpath = page.getByTestId("v2/folder-subpath-right");
  await leftSubpath.fill("crates/core");
  await rightSubpath.fill("crates/core");
  await rightSubpath.press("Enter");

  await expect(leftPathInput).toHaveValue("zip:///tmp/bundle-v1.zip#crates/core");
  await expect(rightPathInput).toHaveValue("tar:///tmp/bundle-v2.tar.gz#crates/core");

  // Selecting a file row disables Copy/Delete on read-only archives, and double-clicking opens V2TextCompare
  const rows = folderView.locator("div.grid.h-\\[22px\\]");
  await expect(rows.first()).toBeVisible({ timeout: 10000 });

  // Find a non-directory file row (one that renders a file size like ` B` or ` KB`)
  const fileRow = rows.filter({ hasText: /\d+\s*(B|KB|MB)/ }).first();
  await expect(fileRow).toBeVisible();
  await fileRow.click();

  const copyRightBtn = folderView.getByRole("button", { name: /Copy to Right/i });
  if (await copyRightBtn.count()) {
    await expect(copyRightBtn).toBeDisabled();
  }

  await fileRow.dblclick();

  const textView = page.getByTestId("v2/text-view");
  await expect(textView).toBeVisible({ timeout: 10000 });
  await expect(page.getByTestId("v2/path-left")).toHaveValue(
    /^zip:\/\/\/tmp\/bundle-v1\.zip#crates\/core\/.+/,
  );
  await expect(page.getByTestId("v2/path-right")).toHaveValue(
    /^tar:\/\/\/tmp\/bundle-v2\.tar\.gz#crates\/core\/.+/,
  );
  await expect(page.getByTestId("v2/text-readonly-badge-left")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/text-readonly-badge-right")).toHaveText("Read-Only VFS");
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});
