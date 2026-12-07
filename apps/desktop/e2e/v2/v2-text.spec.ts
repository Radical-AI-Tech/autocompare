/**
 * AutoCompare v2 — Text Compare living E2E spec.
 *
 * Verifies:
 *  - Demo diff rows render immediately with zero error banner
 *  - Dual path bar inputs (v2/path-left, v2/path-right) and toolbar filters work cleanly
 *  - Direct click-to-type notepad editing, double-click word selection (no collapse),
 *    and Enter line split with live re-diff
 *  - Shift+Click multi-line range selection + range merge + Ctrl+Z undo
 */
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/?v2=1", { waitUntil: "domcontentloaded" });
  await expect(page.getByTestId("v2/shell")).toBeVisible({ timeout: 15000 });
  await page.getByTestId("v2/home-card-text").click();
  await expect(page.getByTestId("v2/text-view")).toBeVisible({ timeout: 10000 });
});

test("text compare: renders diff rows, path bar, and toolbar controls", async ({ page }) => {
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
  await expect(page.getByTestId("v2/path-left")).toBeVisible();
  await expect(page.getByTestId("v2/path-right")).toBeVisible();
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Filter buttons in unified toolbar
  await page.getByTestId("v2/toolbar-diffs").click();
  await expect(page.getByTestId("v2/text-view")).toBeVisible();
  await page.getByTestId("v2/toolbar-all").click();
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible();

  // Find bar via shortcut and Esc dismiss
  await page.keyboard.press("Control+f");
  const findInput = page.locator("input[placeholder*='Find']");
  await expect(findInput).toBeVisible();
  await findInput.fill("line");
  await page.keyboard.press("Escape");
  await expect(findInput).toHaveCount(0);

  // Swap sides swaps path inputs without error
  const beforeLeft = await page.getByTestId("v2/path-left").inputValue();
  const beforeRight = await page.getByTestId("v2/path-right").inputValue();
  await page.getByTestId("v2/toolbar-swap").click();
  await expect(page.getByTestId("v2/path-left")).toHaveValue(beforeRight);
  await expect(page.getByTestId("v2/path-right")).toHaveValue(beforeLeft);
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});

test("text compare: notepad click-to-type, double-click word select, and Enter line split", async ({ page }) => {
  const row0 = page.getByTestId("v2/text-row-0");
  await expect(row0).toBeVisible({ timeout: 10000 });

  // Single-click Left code cell mounts seamless borderless input immediately
  const leftCell = row0.locator("div").first();
  await leftCell.click();
  const editor = row0.locator("input[type='text']").first();
  await expect(editor).toBeVisible();

  // Double-click word inside editor preserves non-empty text selection
  await editor.dblclick();
  const selLen = await editor.evaluate((el: HTMLInputElement) => (el.selectionEnd ?? 0) - (el.selectionStart ?? 0));
  expect(selLen).toBeGreaterThan(0);

  // Type and press Enter to split line live
  await editor.press("End");
  await editor.type(" edited");
  await editor.press("Enter");
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
  await expect(page.getByTestId("v2/text-row-1")).toBeVisible();
});

test("text compare: Shift+Click multi-line range merge and Ctrl+Z undo", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Jump to first diff section via toolbar Next
  await page.getByTestId("v2/toolbar-next").click();
  const detailCopyLeft = page.getByTestId("v2/detail-copy-line-left");
  await expect(detailCopyLeft).toBeVisible();

  // Shift+Click two rows ahead via line-number gutter to form a multi-line range
  const rows = page.locator("[data-testid^='v2/text-row-']");
  const count = await rows.count();
  expect(count).toBeGreaterThan(4);
  await rows.nth(6).locator("span").nth(1).click();
  await rows.nth(9).locator("span").nth(1).click({ modifiers: ["Shift"] });
  await expect(detailCopyLeft).toContainText("Copy 4 Lines");

  // Merge selected range and verify Undo via Ctrl+Z
  await detailCopyLeft.click();
  await expect(page.getByTestId("v2/statusbar")).toContainText("Copied 4 lines");
  await page.keyboard.press("Control+z");
  await expect(page.getByTestId("v2/statusbar")).toContainText("Undid");
});

test("text compare: Rules dialog covers Specs, Format, Importance, Alignment, and Replacements", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Open Rules dialog from toolbar
  await page.getByTestId("v2/toolbar-rules").click();
  await expect(page.getByTestId("v2/rules-tab-importance")).toHaveAttribute("aria-selected", "true");

  // Specs tab: both file path specs are editable
  await page.getByTestId("v2/rules-tab-specs").click();
  await expect(page.getByTestId("v2/rules-spec-left")).toBeVisible();
  await expect(page.getByTestId("v2/rules-spec-right")).toBeVisible();

  // Format tab: per-side encoding dropdowns visible
  await page.getByTestId("v2/rules-tab-format").click();
  await expect(page.getByTestId("v2/rules-left-encoding")).toBeVisible();
  await expect(page.getByTestId("v2/rules-right-encoding")).toBeVisible();

  // Importance tab: add ISO Timestamps unimportant grammar preset
  await page.getByTestId("v2/rules-tab-importance").click();
  await page.getByTestId("v2/rules-add-preset-0").click();

  // Alignment tab: switch to Unaligned and toggle Never align differences
  await page.getByTestId("v2/rules-tab-alignment").click();
  await page.getByTestId("v2/rules-align-unaligned").check();
  await page.getByTestId("v2/rules-never-align").check();

  // Replacements tab: add a replacement rule
  await page.getByTestId("v2/rules-tab-replacements").click();
  await page.getByTestId("v2/rules-add-replacement").click();

  // Apply and confirm zero errors
  await page.getByTestId("v2/rules-ok").click();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
  await expect(page.getByTestId("v2/statusbar")).toContainText("Applied session rules");
});

test("text compare: Minor unimportant toggle and F7 manual line alignment", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Toggle Minor unimportant differences button cleanly
  await page.getByTestId("v2/toolbar-minor").click();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);

  // Select row 2 and press F7 to start Align With mode
  await page.getByTestId("v2/text-row-2").locator("span").nth(1).click();
  await page.keyboard.press("F7");
  const alignBanner = page.getByTestId("v2/align-banner");
  await expect(alignBanner).toBeVisible();

  // Click a right-side cell on row 4 to pin manual alignment
  await page.getByTestId("v2/text-row-4").locator("div").nth(1).click();
  await expect(alignBanner).toContainText("1 manual alignment");
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
});

test("text compare: Ctrl+H opens Find & Replace and replaces text cleanly", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  await page.keyboard.press("Control+h");
  const findInput = page.locator("input[placeholder*='Find']");
  const replaceInput = page.getByTestId("v2/replace-input");
  await expect(findInput).toBeVisible();
  await expect(replaceInput).toBeVisible();

  await findInput.fill("common");
  await replaceInput.fill("shared");
  await page.getByTestId("v2/replace-all").click();
  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
  await expect(page.getByTestId("v2/statusbar")).toContainText("Replaced");
});

test("text compare: Cmd+A seamlessly promotes to full-pane in-memory notepad and Escape returns to Aligned Diff with full gutter", async ({ page }) => {
  const row0 = page.getByTestId("v2/text-row-0");
  await expect(row0).toBeVisible({ timeout: 10000 });

  // No explicit mode toggle bar should be shown
  await expect(page.getByTestId("v2/text-mode-diff")).toHaveCount(0);
  await expect(page.getByTestId("v2/text-mode-notepad")).toHaveCount(0);

  // Clicking a line and pressing Ctrl+A silently promotes to full-pane notepad with all text selected
  await row0.locator("div").first().click();
  const lineEditor = row0.locator("input[type='text']").first();
  await expect(lineEditor).toBeVisible();
  await lineEditor.press("Control+a");

  const leftArea = page.getByTestId("v2/text-notepad-left");
  const rightArea = page.getByTestId("v2/text-notepad-right");
  await expect(leftArea).toBeVisible();
  await expect(rightArea).toBeVisible();

  const selStats = await leftArea.evaluate((el: HTMLTextAreaElement) => ({
    len: el.value.length,
    sel: (el.selectionEnd ?? 0) - (el.selectionStart ?? 0),
  }));
  expect(selStats.len).toBeGreaterThan(10);
  expect(selStats.sel).toBe(selStats.len);

  // Replacing both buffers computes live in-memory diff; Escape silently returns to Aligned Diff with full gutter
  await leftArea.fill("line one\nline two edited\nline three");
  await rightArea.fill("line one\nline two original\nline three");
  await rightArea.press("Escape");

  await expect(page.getByTestId("v2/text-row-1")).toContainText("line two edited");
  await expect(page.getByTestId("v2/text-row-1")).toContainText("line two original");
  await expect(page.getByLabel("Difference overview map")).toBeVisible();
  await expect(page.getByTestId("v2/copy-block-left-1")).toBeVisible();
});

test("text compare: Shift+ArrowDown and mouse drag multi-line select cut lines cleanly", async ({ page }) => {
  const row0 = page.getByTestId("v2/text-row-0");
  await expect(row0).toBeVisible({ timeout: 10000 });

  // 1) Keyboard Shift+ArrowDown from row 0 selects into line 1 and cuts cleanly
  await row0.locator("div").first().click();
  const lineEditor = row0.locator("input[type='text']").first();
  await expect(lineEditor).toBeVisible();
  await lineEditor.press("Home");
  await lineEditor.press("Shift+ArrowDown");

  const leftArea = page.getByTestId("v2/text-notepad-left");
  await expect(leftArea).toBeVisible();
  const beforeLen = await leftArea.evaluate((el: HTMLTextAreaElement) => el.value.length);
  const shiftSel = await leftArea.evaluate((el: HTMLTextAreaElement) =>
    el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0),
  );
  expect(shiftSel).toContain("\n");

  // Cut/delete selected multi-line text
  await leftArea.press("Backspace");
  const afterShiftLen = await leftArea.evaluate((el: HTMLTextAreaElement) => el.value.length);
  expect(afterShiftLen).toBeLessThan(beforeLen);

  // Return to Aligned Diff via Escape
  await leftArea.press("Escape");
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible();

  // 2) Mouse drag-select from row 0 across to row 2 on left side selects multiple lines for cut
  const cell0 = page.getByTestId("v2/text-row-0").locator("div").first();
  const cell2 = page.getByTestId("v2/text-row-2").locator("div").first();
  const box0 = await cell0.boundingBox();
  const box2 = await cell2.boundingBox();
  expect(box0 && box2).toBeTruthy();
  await page.mouse.move(box0!.x + 12, box0!.y + box0!.height / 2);
  await page.mouse.down();
  await page.mouse.move(box2!.x + 40, box2!.y + box2!.height / 2, { steps: 6 });
  await page.mouse.up();

  await expect(leftArea).toBeVisible();
  const dragSel = await leftArea.evaluate((el: HTMLTextAreaElement) =>
    el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0),
  );
  expect(dragSel).toContain("\n");
  const preDragCutLen = await leftArea.evaluate((el: HTMLTextAreaElement) => el.value.length);
  await leftArea.press("Backspace");
  const postDragCutLen = await leftArea.evaluate((el: HTMLTextAreaElement) => el.value.length);
  expect(postDragCutLen).toBeLessThan(preDragCutLen);
});

test("text compare: loading a single file displays its contents immediately without waiting for second file", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Clear right path and submit only left path
  await page.getByTestId("v2/path-left").fill("tools/parity-harness/fixtures/t_left.txt");
  await page.getByTestId("v2/path-right").fill("");
  await page.getByTestId("v2/path-left").press("Enter");

  await expect(page.getByTestId("v2/error-banner")).toHaveCount(0);
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });
  const rowText = await page.getByTestId("v2/text-row-0").textContent();
  expect((rowText ?? "").trim().length).toBeGreaterThan(0);
});

test("text compare: Ctrl+S saves the active file (not the session) and Ctrl+Shift+S saves the session", async ({ page }) => {
  await expect(page.getByTestId("v2/text-row-0")).toBeVisible({ timeout: 10000 });

  // Ctrl+S should save the file and show file-saved status, NOT the "Session saved" toast
  await page.keyboard.press("Control+s");
  await expect(page.getByTestId("v2/statusbar")).toContainText("Saved ");
  await expect(page.getByTestId("v2/toast")).toHaveCount(0);

  // Ctrl+Shift+S should save the workspace session
  await page.keyboard.press("Control+Shift+s");
  await expect(page.getByTestId("v2/toast")).toContainText("Session saved");
});
