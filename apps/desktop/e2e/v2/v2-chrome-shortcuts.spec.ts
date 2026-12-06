/**
 * AutoCompare v2 — Chrome, Modals, Command Palette & Shortcuts E2E spec.
 *
 * Verifies:
 *  - Export Report modal opens on active session and dismisses on Esc
 *  - Command Palette filters actions and switches views via keyboard
 *  - Multi-tab bar keeps chrome within viewport with zero horizontal overflow
 */
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/?v2=1", { waitUntil: "domcontentloaded" });
  await expect(page.getByTestId("v2/shell")).toBeVisible({ timeout: 15000 });
});

test("chrome & modals: export report, command palette, and viewport layout", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));

  // Open Text Compare so session-scoped chrome buttons appear
  await page.getByTestId("v2/home-card-text").click();
  await expect(page.getByTestId("v2/text-view")).toBeVisible({ timeout: 10000 });

  // Export Report modal opens and closes cleanly
  await page.getByTestId("v2/export-report").click();
  await expect(page.getByTestId("v2/modal")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("v2/modal")).toHaveCount(0);

  // Command Palette opens via button and filters cleanly
  await page.getByTestId("v2/open-palette").click();
  await expect(page.getByTestId("v2/command-palette")).toBeVisible();
  const paletteInput = page.getByTestId("v2/command-palette").locator("input");
  await paletteInput.fill("Hex");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("v2/hex-view")).toBeVisible({ timeout: 10000 });

  // Verify no horizontal overflow at 1280x800
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBeLessThanOrEqual(1);
  expect(errors).toEqual([]);
});

test("tab bar + button creates a new Home tab without opening a modal", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));

  const tablist = page.getByTestId("v2/tablist");
  const tabButtons = tablist.locator("[data-testid^='v2/tab-']");
  await expect(tabButtons).toHaveCount(1);

  // Clicking + creates an active "New Tab" showing Home, with no modal opened
  await page.getByTestId("v2/new-tab").click();
  await expect(page.getByTestId("v2/modal")).toHaveCount(0);
  await expect(page.getByTestId("v2/home")).toBeVisible();
  await expect(page.getByTestId("v2/toolbar")).toHaveCount(0);
  await expect(tabButtons).toHaveCount(2);
  const newTab = tablist.getByRole("button", { name: "New Tab", exact: true });
  await expect(newTab).toHaveAttribute("aria-current", "page");

  // Picking a comparison from that empty Home tab replaces it in place (still 2 tabs)
  await page.getByTestId("v2/home-card-text").click();
  await expect(page.getByTestId("v2/text-view")).toBeVisible({ timeout: 10000 });
  await expect(tabButtons).toHaveCount(2);

  // Clicking + while on a comparison opens another empty Home tab that can be closed cleanly
  await page.getByTestId("v2/new-tab").click();
  await expect(page.getByTestId("v2/modal")).toHaveCount(0);
  await expect(page.getByTestId("v2/home")).toBeVisible();
  await expect(tabButtons).toHaveCount(3);
  await page.getByRole("button", { name: "Close New Tab" }).click();
  await expect(tabButtons).toHaveCount(2);
  await expect(page.getByTestId("v2/text-view")).toBeVisible();

  expect(errors).toEqual([]);
});

test("Help -> About AutoCompare opens About modal cleanly", async ({ page }) => {
  await page.goto("/?v2=1", { waitUntil: "domcontentloaded" });
  await expect(page.getByTestId("v2/shell")).toBeVisible({ timeout: 15000 });

  await page.getByTestId("v2/menu-help").click();
  const aboutItem = page.getByRole("button", { name: "About AutoCompare", exact: true });
  await expect(aboutItem).toBeVisible();
  await aboutItem.click();

  await expect(page.getByTestId("v2/about-modal")).toBeVisible({ timeout: 5000 });
  await page.getByTestId("v2/about-close").click();
  await expect(page.getByTestId("v2/about-modal")).toHaveCount(0);
});

test("Home sidebar shows Recent, Pinned, and Saved tabs and records opened sessions", async ({ page }) => {
  await page.goto("/?v2=1", { waitUntil: "domcontentloaded" });
  await expect(page.getByTestId("v2/home")).toBeVisible({ timeout: 15000 });

  await expect(page.getByRole("button", { name: "Recent", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /Pinned \(/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /Saved \(/ })).toBeVisible();

  await page.getByTestId("v2/home-card-text").click();
  await expect(page.getByTestId("v2/text-view")).toBeVisible({ timeout: 10000 });

  await page.getByTestId("v2/tab-home").click();
  await expect(page.getByTestId("v2/home")).toBeVisible();
  await expect(page.getByText("Text Compare").first()).toBeVisible();
});
