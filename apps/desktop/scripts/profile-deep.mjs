import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(__dirname, "..");
const repoRoot = path.resolve(desktopDir, "../..");

const outArgIdx = process.argv.indexOf("--out");
const outPath =
  outArgIdx !== -1 && process.argv[outArgIdx + 1]
    ? path.resolve(process.cwd(), process.argv[outArgIdx + 1])
    : path.join(repoRoot, ".unlazy", "perf-deep-baseline.json");

const PORT = 4174;
const BASE_URL = `http://localhost:${PORT}`;

function startPreviewServer() {
  const proc = spawn("pnpm", ["exec", "vite", "preview", "--port", String(PORT), "--strictPort"], {
    cwd: desktopDir,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, VITE_MOCK_IPC: "1" },
  });
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("vite preview startup timeout")), 15000);
    const onData = (chunk) => {
      const text = chunk.toString();
      if (text.includes(String(PORT)) || text.includes("Local:")) {
        clearTimeout(timer);
        resolve(proc);
      }
    };
    proc.stdout.on("data", onData);
    proc.stderr.on("data", onData);
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`vite preview exited early with code ${code}`));
    });
  });
}

function metricsMap(cdpMetrics) {
  const m = {};
  for (const item of cdpMetrics.metrics || []) {
    m[item.name] = item.value;
  }
  return m;
}

function diffMetrics(before, after) {
  const keys = [
    "LayoutCount",
    "LayoutDuration",
    "RecalcStyleCount",
    "RecalcStyleDuration",
    "ScriptDuration",
    "TaskDuration",
    "JSHeapUsedSize",
    "Nodes",
  ];
  const out = {};
  for (const k of keys) {
    if (typeof before[k] === "number" && typeof after[k] === "number") {
      const delta = after[k] - before[k];
      out[k] = k.endsWith("Duration") ? Number((delta * 1000).toFixed(2)) : delta;
    }
  }
  return out;
}

async function main() {
  let server;
  let browser;
  try {
    server = await startPreviewServer();
    browser = await chromium.launch({
      headless: true,
      args: ["--no-sandbox", "--disable-setuid-sandbox"],
    });
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      deviceScaleFactor: 2,
    });
    const page = await context.newPage();
    const cdp = await context.newCDPSession(page);
    await cdp.send("Performance.enable");

    await page.addInitScript(() => {
      window.__deepPerf = { clsEntries: [], longTasks: [] };
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__deepPerf.clsEntries.push({
              value: entry.value,
              hadRecentInput: entry.hadRecentInput,
              startTime: Math.round(entry.startTime * 100) / 100,
              sources: (entry.sources || []).map((s) => ({
                node: s.node ? `${s.node.tagName}#${s.node.getAttribute?.("data-testid") || ""}` : null,
                prev: s.previousRect ? { x: s.previousRect.x, y: s.previousRect.y, w: s.previousRect.width, h: s.previousRect.height } : null,
                curr: s.currentRect ? { x: s.currentRect.x, y: s.currentRect.y, w: s.currentRect.width, h: s.currentRect.height } : null,
              })),
            });
          }
        }).observe({ type: "layout-shift", buffered: true });
      } catch {}
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__deepPerf.longTasks.push({
              startTime: Math.round(entry.startTime * 100) / 100,
              duration: Math.round(entry.duration * 100) / 100,
            });
          }
        }).observe({ type: "longtask", buffered: true });
      } catch {}
    });

    await page.goto(`${BASE_URL}/?v2=1`, { waitUntil: "load" });
    await page.getByTestId("v2/shell").waitFor({ state: "visible", timeout: 15000 });
    await page.waitForTimeout(300);

    // Profile Ctrl+K (Meta+k / Control+k) open, type, backspace, close
    await page.evaluate(() => {
      window.__deepPerf.clsEntries = [];
      window.__deepPerf.longTasks = [];
      window.__boxTrace = [];
      const traceFrames = () => {
        const pal = document.querySelector('[data-testid="v2/command-palette"]');
        const card = pal ? pal.firstElementChild : null;
        const input = pal ? pal.querySelector("input") : null;
        const shell = document.querySelector('[data-testid="v2/shell"]');
        const home = document.querySelector('[data-testid="v2/home"]');
        const r = (el) => {
          if (!el) return null;
          const b = el.getBoundingClientRect();
          return { x: Math.round(b.x * 10) / 10, y: Math.round(b.y * 10) / 10, w: Math.round(b.width * 10) / 10, h: Math.round(b.height * 10) / 10 };
        };
        window.__boxTrace.push({
          t: Math.round(performance.now() * 10) / 10,
          activeTag: document.activeElement?.tagName,
          card: r(card),
          input: r(input),
          shell: r(shell),
          home: r(home),
        });
        if (window.__tracingBoxes) requestAnimationFrame(traceFrames);
      };
      window.__tracingBoxes = true;
      requestAnimationFrame(traceFrames);
    });

    const beforeCtrlK = metricsMap(await cdp.send("Performance.getMetrics"));
    const t0 = performance.now();
    await page.keyboard.press(process.platform === "darwin" ? "Meta+k" : "Control+k");
    await page.getByTestId("v2/command-palette").waitFor({ state: "visible", timeout: 5000 });
    await page.waitForTimeout(120);
    await page.keyboard.type("folder", { delay: 20 });
    await page.waitForTimeout(80);
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Backspace");
    await page.waitForTimeout(80);
    await page.keyboard.press("Escape");
    await page.getByTestId("v2/command-palette").waitFor({ state: "hidden", timeout: 5000 });
    await page.waitForTimeout(60);
    const t1 = performance.now();
    const afterCtrlK = metricsMap(await cdp.send("Performance.getMetrics"));

    const ctrlKData = await page.evaluate(() => {
      window.__tracingBoxes = false;
      const trace = window.__boxTrace || [];
      let maxCardYJump = 0;
      let maxCardHJump = 0;
      let maxInputYJump = 0;
      let maxHomeYJump = 0;
      let prevCard = null;
      let prevInput = null;
      let prevHome = null;
      for (const f of trace) {
        if (f.card && prevCard) {
          maxCardYJump = Math.max(maxCardYJump, Math.abs(f.card.y - prevCard.y));
          maxCardHJump = Math.max(maxCardHJump, Math.abs(f.card.h - prevCard.h));
        }
        if (f.card) prevCard = f.card;
        if (f.input && prevInput) {
          maxInputYJump = Math.max(maxInputYJump, Math.abs(f.input.y - prevInput.y));
        }
        if (f.input) prevInput = f.input;
        if (f.home && prevHome) {
          maxHomeYJump = Math.max(maxHomeYJump, Math.abs(f.home.y - prevHome.y));
        }
        if (f.home) prevHome = f.home;
      }
      const cls = window.__deepPerf.clsEntries
        .filter((e) => !e.hadRecentInput)
        .reduce((s, e) => s + e.value, 0);
      return {
        cls: Math.round(cls * 10000) / 10000,
        clsEntries: window.__deepPerf.clsEntries,
        longTasks: window.__deepPerf.longTasks,
        maxCardYJump,
        maxCardHJump,
        maxInputYJump,
        maxHomeYJump,
        maxBoxJumpPx: Math.max(maxCardYJump, maxInputYJump, maxHomeYJump),
        framesCaptured: trace.length,
        sampleCardHeights: [...new Set(trace.filter((t) => t.card).map((t) => t.card.h))],
      };
    });

    // Profile all remaining views + theme toggle + settings modal
    const viewTimings = {};
    const allViews = [
      ["text", "v2/text-view"],
      ["folder", "v2/folder-view"],
      ["table", "v2/table-view"],
      ["hex", "v2/hex-view"],
      ["merge", "v2/merge-view"],
      ["folderMerge", "v2/foldermerge-view"],
      ["sync", "v2/sync-view"],
      ["media", "v2/media-view"],
    ];

    for (const [kind, testId] of allViews) {
      const card = page.getByTestId(`v2/home-card-${kind}`);
      if (!(await card.isVisible().catch(() => false))) {
        await page.locator('[data-testid^="v2/tab-"]').first().click();
        await card.waitFor({ state: "visible", timeout: 5000 });
      }
      const bm = metricsMap(await cdp.send("Performance.getMetrics"));
      const vt0 = performance.now();
      await card.click();
      await page.getByTestId(testId).waitFor({ state: "visible", timeout: 10000 });
      await page.waitForTimeout(100);
      const vt1 = performance.now();
      const am = metricsMap(await cdp.send("Performance.getMetrics"));
      viewTimings[kind] = {
        wallMs: Math.round((vt1 - vt0) * 100) / 100,
        cdpDelta: diffMetrics(bm, am),
      };
    }

    // Theme toggle stress across open tabs
    const bmTheme = metricsMap(await cdp.send("Performance.getMetrics"));
    const tt0 = performance.now();
    await page.getByTestId("v2/toggle-theme").click();
    await page.waitForTimeout(50);
    await page.getByTestId("v2/toggle-theme").click();
    await page.waitForTimeout(50);
    const tt1 = performance.now();
    const amTheme = metricsMap(await cdp.send("Performance.getMetrics"));

    const result = {
      timestamp: new Date().toISOString(),
      ctrlK: {
        wallMs: Math.round((t1 - t0) * 100) / 100,
        cdpDelta: diffMetrics(beforeCtrlK, afterCtrlK),
        ...ctrlKData,
      },
      viewTimings,
      themeToggleDouble: {
        wallMs: Math.round((tt1 - tt0) * 100) / 100,
        cdpDelta: diffMetrics(bmTheme, amTheme),
      },
    };

    fs.mkdirSync(path.dirname(outPath), { recursive: true });
    fs.writeFileSync(outPath, JSON.stringify(result, null, 2));
    console.log("Deep profile written to", outPath);
    console.log(JSON.stringify(result, null, 2));
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (server) server.kill("SIGTERM");
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
