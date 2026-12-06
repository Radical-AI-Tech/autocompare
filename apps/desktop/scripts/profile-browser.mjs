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
    : path.join(repoRoot, ".unlazy", "perf-baseline.json");

const PORT = 4173;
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

function summarizeCpuProfile(profile, topN = 12) {
  const nodesById = new Map();
  for (const n of profile.nodes || []) {
    nodesById.set(n.id, n);
  }
  const hitCounts = new Map();
  let totalHits = 0;
  for (const id of profile.samples || []) {
    totalHits++;
    const node = nodesById.get(id);
    if (!node) continue;
    const cf = node.callFrame || {};
    const fn = cf.functionName || "(anonymous)";
    const url = cf.url ? cf.url.replace(BASE_URL, "") : "(native)";
    if (url === "(native)" && fn === "(idle)") continue;
    const key = `${fn} @ ${url}:${cf.lineNumber ?? 0}`;
    hitCounts.set(key, (hitCounts.get(key) || 0) + 1);
  }
  const durationUs = (profile.endTime || 0) - (profile.startTime || 0);
  const entries = [...hitCounts.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, topN)
    .map(([name, hits]) => ({
      name,
      hits,
      pct: totalHits > 0 ? Number(((hits / totalHits) * 100).toFixed(2)) : 0,
      estMs: totalHits > 0 ? Number(((hits / totalHits) * (durationUs / 1000)).toFixed(2)) : 0,
    }));
  return { durationMs: Number((durationUs / 1000).toFixed(2)), totalSamples: totalHits, topSelf: entries };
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
    await cdp.send("Profiler.enable");
    await cdp.send("Profiler.setSamplingInterval", { interval: 100 }); // 100us

    await page.addInitScript(() => {
      window.__perfEvents = { paints: [], lcp: null, cls: 0, longTasks: [] };
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__perfEvents.paints.push({
              name: entry.name,
              startTime: Math.round(entry.startTime * 100) / 100,
            });
          }
        }).observe({ type: "paint", buffered: true });
      } catch {}
      try {
        new PerformanceObserver((list) => {
          const entries = list.getEntries();
          const last = entries[entries.length - 1];
          if (last) {
            window.__perfEvents.lcp = Math.round(last.startTime * 100) / 100;
          }
        }).observe({ type: "largest-contentful-paint", buffered: true });
      } catch {}
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            if (!entry.hadRecentInput) {
              window.__perfEvents.cls += entry.value;
            }
          }
        }).observe({ type: "layout-shift", buffered: true });
      } catch {}
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__perfEvents.longTasks.push({
              name: entry.name,
              startTime: Math.round(entry.startTime * 100) / 100,
              duration: Math.round(entry.duration * 100) / 100,
            });
          }
        }).observe({ type: "longtask", buffered: true });
      } catch {}
    });

    // 1. Cold load
    await cdp.send("Profiler.start");
    const navStart = performance.now();
    await page.goto(`${BASE_URL}/?v2=1`, { waitUntil: "load" });
    await page.getByTestId("v2/shell").waitFor({ state: "visible", timeout: 15000 });
    await page.waitForTimeout(400);
    const navEnd = performance.now();
    const { profile: loadProfile } = await cdp.send("Profiler.stop");
    const loadCdpMetrics = metricsMap(await cdp.send("Performance.getMetrics"));

    const loadPerf = await page.evaluate(() => {
      const nav = performance.getEntriesByType("navigation")[0];
      const resources = performance.getEntriesByType("resource").map((r) => ({
        name: r.name.replace(location.origin, ""),
        initiatorType: r.initiatorType,
        duration: Math.round(r.duration * 100) / 100,
        transferSize: r.transferSize,
        encodedBodySize: r.encodedBodySize,
        decodedBodySize: r.decodedBodySize,
      }));
      const totalTransfer = resources.reduce((s, r) => s + (r.transferSize || 0), 0);
      const totalDecoded = resources.reduce((s, r) => s + (r.decodedBodySize || 0), 0);
      const jsResources = resources.filter((r) => r.name.endsWith(".js"));
      const cssResources = resources.filter((r) => r.name.endsWith(".css"));
      return {
        navigation: nav
          ? {
              ttfbMs: Math.round((nav.responseStart - nav.requestStart) * 100) / 100,
              domInteractiveMs: Math.round(nav.domInteractive * 100) / 100,
              domContentLoadedMs: Math.round(nav.domContentLoadedEventEnd * 100) / 100,
              loadEventMs: Math.round(nav.loadEventEnd * 100) / 100,
            }
          : null,
        paints: window.__perfEvents.paints,
        lcpMs: window.__perfEvents.lcp,
        cls: Math.round(window.__perfEvents.cls * 10000) / 10000,
        longTasks: window.__perfEvents.longTasks,
        resourceSummary: {
          count: resources.length,
          totalTransferKB: Math.round((totalTransfer / 1024) * 100) / 100,
          totalDecodedKB: Math.round((totalDecoded / 1024) * 100) / 100,
          jsCount: jsResources.length,
          jsTransferKB: Math.round((jsResources.reduce((s, r) => s + r.transferSize, 0) / 1024) * 100) / 100,
          jsDecodedKB: Math.round((jsResources.reduce((s, r) => s + r.decodedBodySize, 0) / 1024) * 100) / 100,
          cssTransferKB: Math.round((cssResources.reduce((s, r) => s + r.transferSize, 0) / 1024) * 100) / 100,
        },
        topResourcesBySize: [...resources].sort((a, b) => b.decodedBodySize - a.decodedBodySize).slice(0, 12),
        domNodes: document.querySelectorAll("*").length,
      };
    });

    // 2. Measure interactions
    const interactions = {};

    async function measureStep(name, fn) {
      await page.evaluate(() => {
        window.__perfEvents.longTasks = [];
      });
      const beforeM = metricsMap(await cdp.send("Performance.getMetrics"));
      await cdp.send("Profiler.start");
      const t0 = performance.now();
      await fn();
      const t1 = performance.now();
      const { profile } = await cdp.send("Profiler.stop");
      const afterM = metricsMap(await cdp.send("Performance.getMetrics"));
      const longTasks = await page.evaluate(() => window.__perfEvents.longTasks);
      const domNodes = await page.evaluate(() => document.querySelectorAll("*").length);
      interactions[name] = {
        wallMs: Math.round((t1 - t0) * 100) / 100,
        longTasks,
        domNodes,
        cdpDelta: diffMetrics(beforeM, afterM),
        cpuProfile: summarizeCpuProfile(profile, 8),
      };
    }

    // Open each view from Home
    const views = [
      ["text", "v2/text-view"],
      ["folder", "v2/folder-view"],
      ["table", "v2/table-view"],
      ["hex", "v2/hex-view"],
      ["merge", "v2/merge-view"],
    ];

    for (const [kind, viewTestId] of views) {
      // Navigate back to Home tab if needed
      const homeCard = page.getByTestId(`v2/home-card-${kind}`);
      if (!(await homeCard.isVisible().catch(() => false))) {
        // Click Home tab (first tab)
        const homeTab = page.locator('[data-testid^="v2/tab-"]').first();
        if (await homeTab.isVisible().catch(() => false)) {
          await homeTab.click();
        }
      }
      await homeCard.waitFor({ state: "visible", timeout: 5000 });
      await measureStep(`open_${kind}`, async () => {
        await homeCard.click();
        await page.getByTestId(viewTestId).waitFor({ state: "visible", timeout: 10000 });
        await page.waitForTimeout(150);
      });
    }

    // Scroll stress in Text Compare (click text tab)
    const textTab = page.locator('[data-testid^="v2/tab-"]', { hasText: /text/i }).first();
    if (await textTab.isVisible().catch(() => false)) {
      await textTab.click();
      await page.getByTestId("v2/text-view").waitFor({ state: "visible" });
      await measureStep("scroll_text_view", async () => {
        const scroller = page.getByTestId("v2/text-view").locator("div").filter({ has: page.locator("div") }).first();
        for (let i = 0; i < 10; i++) {
          await page.mouse.wheel(0, 400);
          await page.waitForTimeout(20);
        }
      });
    }

    // Command palette open + filter
    await measureStep("command_palette_open_filter", async () => {
      await page.keyboard.press(process.platform === "darwin" ? "Meta+k" : "Control+k");
      const palette = page.getByTestId("v2/command-palette");
      await palette.waitFor({ state: "visible", timeout: 5000 });
      await page.keyboard.type("folder", { delay: 10 });
      await page.waitForTimeout(50);
      await page.keyboard.press("Escape");
      await palette.waitFor({ state: "hidden", timeout: 5000 });
    });

    const result = {
      timestamp: new Date().toISOString(),
      url: `${BASE_URL}/?v2=1`,
      load: {
        wallMs: Math.round((navEnd - navStart) * 100) / 100,
        ...loadPerf,
        cdpMetrics: {
          JSHeapUsedMB: Math.round((loadCdpMetrics.JSHeapUsedSize / (1024 * 1024)) * 100) / 100,
          JSHeapTotalMB: Math.round((loadCdpMetrics.JSHeapTotalSize / (1024 * 1024)) * 100) / 100,
          LayoutCount: loadCdpMetrics.LayoutCount,
          LayoutDurationMs: Math.round(loadCdpMetrics.LayoutDuration * 1000 * 100) / 100,
          RecalcStyleCount: loadCdpMetrics.RecalcStyleCount,
          RecalcStyleDurationMs: Math.round(loadCdpMetrics.RecalcStyleDuration * 1000 * 100) / 100,
          ScriptDurationMs: Math.round(loadCdpMetrics.ScriptDuration * 1000 * 100) / 100,
        },
        cpuProfile: summarizeCpuProfile(loadProfile, 12),
      },
      interactions,
    };

    fs.mkdirSync(path.dirname(outPath), { recursive: true });
    fs.writeFileSync(outPath, JSON.stringify(result, null, 2));
    console.log("Profile written to", outPath);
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
