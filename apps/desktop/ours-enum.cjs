const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

const OUT = '/tmp/ours-full';
const BASE = 'http://localhost:1735/';
fs.mkdirSync(OUT, { recursive: true });

const results = [];
function rec(name, info) { results.push({ control: name, ...info }); }
async function shot(page, name) {
  const safe = name.replace(/[^a-z0-9-_]+/gi, '-').slice(0, 120);
  const p = path.join(OUT, safe + '.png');
  await page.screenshot({ path: p });
  return p;
}
async function ls(page) {
  return await page.evaluate(() => {
    const o = {};
    for (let i = 0; i < localStorage.length; i++) { const k = localStorage.key(i); o[k] = localStorage.getItem(k); }
    return { url: location.href, ls: o };
  });
}
async function interact(page, name, fn, note) {
  const before = await ls(page);
  let err = null, after = null;
  try { await fn(); await page.waitForTimeout(450); } catch (e) { err = String(e && e.message || e).slice(0, 300); }
  try { after = await ls(page); } catch (e) { after = { url: '?', ls: {} }; }
  let p = null;
  try { p = await shot(page, name); } catch (e) { p = 'SHOT-FAILED: ' + e.message; }
  // dialog/modal visibility
  let overlay = '';
  try {
    overlay = await page.evaluate(() => {
      const els = [...document.querySelectorAll('[data-testid]')].filter(e => /modal|palette|confirm|report|script|shortcuts|settings|profiles|formats|spotlight|toast|banner|rules|find|replace|format|context|menu/i.test(e.getAttribute('data-testid') || ''));
      return els.map(e => e.getAttribute('data-testid') + ' :: ' + (e.textContent || '').slice(0, 120)).join(' | ').slice(0, 800);
    });
  } catch (e) { overlay = 'eval-fail'; }
  rec(name, { note, err, beforeUrl: before.url, afterUrl: after.url, lsChanged: JSON.stringify(before.ls) !== JSON.stringify(after.ls), overlay, screenshot: p });
}

(async () => {
  const browser = await chromium.launch({ headless: true });
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await ctx.addInitScript(() => { try { localStorage.setItem('autocompare.v2.demoMode.v1', '1'); } catch {} });
  const page = await ctx.newPage();
  const errors = [];
  page.on('pageerror', e => errors.push('pageerror: ' + String(e).slice(0, 200)));
  page.on('console', m => { if (m.type() === 'error') errors.push('console: ' + m.text().slice(0, 200)); });

  await page.goto(BASE, { waitUntil: 'networkidle' });
  await page.waitForTimeout(1500);
  await shot(page, '00-home-initial');

  // ---- A. Accessibility snapshot: list EVERYTHING ----
  const ax = await page.evaluate(() => {
    const out = [];
    const els = document.querySelectorAll('button, input, select, textarea, [role="button"], [role="tab"], [role="menuitem"], [role="menuitemcheckbox"], [role="checkbox"], [role="switch"], [role="combobox"], [role="link"], a, [role="option"]');
    els.forEach((el, i) => {
      const tag = el.tagName.toLowerCase();
      const role = el.getAttribute('role') || '';
      const name = (el.getAttribute('aria-label') || el.textContent || el.getAttribute('placeholder') || el.getAttribute('title') || '').trim().slice(0, 80).replace(/\s+/g, ' ');
      const testid = el.getAttribute('data-testid') || '';
      const type = el.getAttribute('type') || '';
      const dis = el.disabled === true || el.getAttribute('aria-disabled') === 'true';
      const vis = (() => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; })();
      out.push({ i, tag, role, type, name, testid, disabled: dis, visible: vis });
    });
    return out;
  });
  fs.writeFileSync(path.join(OUT, 'ax-home.json'), JSON.stringify(ax, null, 1));
  rec('ax-tree-home-count', { note: `home interactive elements: ${ax.length}`, err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: path.join(OUT, '00-home-initial.png') });

  // helper to click by testid if present
  async function has(sel) { return (await page.locator(sel).count()) > 0; }

  // ---- B. Menubar top-levels ----
  const menus = await page.locator('[data-testid^="v2/menu-"]').all();
  const menuIds = [];
  for (const m of menus) { try { menuIds.push(await m.getAttribute('data-testid')); } catch {} }
  rec('menubar-toplevels', { note: 'menubar testids: ' + menuIds.join(', '), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });
  for (const mid of menuIds) {
    await interact(page, `menu-open-${mid.replace('v2/', '')}`, async () => {
      await page.locator(`[data-testid="${mid}"]`).first().click();
    }, 'open top-level menu ' + mid);
    // click first item? just screenshot open state then Escape
    await page.keyboard.press('Escape');
    await page.waitForTimeout(250);
  }

  // ---- C. Toolbar buttons (home state: many disabled) ----
  const tbBtns = await page.locator('[data-testid^="v2/toolbar-"]').all();
  const tbIds = [];
  for (const b of tbBtns) { try { tbIds.push(await b.getAttribute('data-testid')); } catch {} }
  rec('toolbar-buttons-home', { note: 'toolbar testids(home): ' + tbIds.join(', '), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });
  for (const tid of tbIds) {
    const dis = await page.locator(`[data-testid="${tid}"]`).first().isDisabled().catch(() => false);
    await interact(page, `toolbar-${tid.replace('v2/toolbar-', '')}-home`, async () => {
      const btn = page.locator(`[data-testid="${tid}"]`).first();
      if (await btn.isDisabled()) throw new Error('disabled-at-home (no-op)');
      await btn.click();
    }, `toolbar btn ${tid} disabled=${dis} at home`);
    await page.keyboard.press('Escape').catch(() => {});
  }

  // ---- D. Header/global controls ----
  for (const sel of ['v2/toggle-theme', 'v2/toggle-demo-mode', 'v2/open-settings', 'v2/open-palette', 'v2/open-shortcuts']) {
    if (await has(`[data-testid="${sel}"]`)) {
      await interact(page, `header-${sel.replace('v2/', '')}`, async () => {
        await page.locator(`[data-testid="${sel}"]`).first().click();
      }, 'header control ' + sel);
      await page.keyboard.press('Escape').catch(() => {});
      await page.waitForTimeout(250);
    } else rec(sel, { note: 'NOT FOUND on home', err: 'missing', beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });
  }

  // ---- E. Home cards + sidebar ----
  const homeCards = await page.locator('[data-testid^="v2/home-card-"]').all();
  const hcIds = [];
  for (const c of homeCards) { try { hcIds.push(await c.getAttribute('data-testid')); } catch {} }
  rec('home-cards', { note: 'home cards: ' + hcIds.join(', '), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });
  const newSessCards = await page.locator('[data-testid^="v2/new-session-card-"]').all();
  const nsIds = [];
  for (const c of newSessCards) { try { nsIds.push(await c.getAttribute('data-testid')); } catch {} }
  rec('new-session-cards', { note: 'new-session cards: ' + nsIds.join(', '), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });

  // sidebar dock/undock
  for (const sel of ['v2/sidebar-dock', 'v2/sidebar-undock']) {
    if (await has(`[data-testid="${sel}"]`)) {
      await interact(page, `sidebar-${sel.replace('v2/', '')}`, async () => { await page.locator(`[data-testid="${sel}"]`).first().click(); }, 'sidebar ' + sel);
    }
  }
  // demo shortcut buttons
  for (const sel of ['v2/demo-text-btn', 'v2/demo-folder-btn']) {
    if (await has(`[data-testid="${sel}"]`)) {
      await interact(page, `demo-${sel.replace('v2/', '')}`, async () => { await page.locator(`[data-testid="${sel}"]`).first().click(); }, 'demo btn ' + sel);
    }
  }

  // ---- F. Modals: open each via menubar command or header ----
  // Use keyboard shortcuts / palette commands where possible. Direct: evaluate window commands?
  // Open New Session modal via Ctrl+O? app uses CmdOrCtrl+O for new session grid? Actually onOpenNewSession. Press it.
  await interact(page, 'modal-new-session-grid', async () => {
    await page.keyboard.press('Control+o');
  }, 'Ctrl+O should open new session modal/grid');
  await shot(page, 'zz-new-session-open');
  // click each new-session card if modal open
  if (await has('[data-testid="v2/new-session-grid"]')) {
    const cards = await page.locator('[data-testid^="v2/new-session-card-"]').all();
    for (const c of cards) {
      let tid = '';
      try { tid = await c.getAttribute('data-testid'); } catch { continue; }
      await interact(page, `newsession-card-${tid.replace('v2/new-session-card-', '')}`, async () => { await c.click(); }, 'click new session card ' + tid);
      // after opening a session tab, go back home for next card? close tab via Ctrl+W
      await page.waitForTimeout(600);
      await page.keyboard.press('Control+w').catch(() => {});
      await page.waitForTimeout(300);
      // reopen grid
      await page.keyboard.press('Control+o').catch(() => {});
      await page.waitForTimeout(400);
    }
  }
  await page.keyboard.press('Escape').catch(() => {});

  // Settings modal direct: click header settings (already did) — ensure open and enumerate its controls
  await interact(page, 'modal-settings-open', async () => {
    const b = page.locator('[data-testid="v2/open-settings"]').first();
    if (await b.count() === 0) throw new Error('no settings btn');
    await b.click();
  }, 'open settings modal');
  if (await has('[data-testid="v2/modal"]')) {
    const inner = await page.evaluate(() => [...document.querySelectorAll('[data-testid="v2/modal"] button, [data-testid="v2/modal"] input, [data-testid="v2/modal"] select')].map(e => (e.getAttribute('data-testid') || e.textContent || e.tagName).trim().slice(0, 60)));
    rec('settings-modal-controls', { note: 'settings inner controls: ' + inner.join(' | ').slice(0, 1000), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });
    await interact(page, 'modal-settings-close', async () => { await page.keyboard.press('Escape'); }, 'close settings');
  }
  // Command palette
  await interact(page, 'modal-palette-open', async () => {
    await page.keyboard.press('Control+k');
  }, 'Ctrl+K palette');
  if (await has('[data-testid="v2/command-palette"]')) {
    await interact(page, 'palette-type-query', async () => {
      const inp = page.locator('[data-testid="v2/command-palette"] input').first();
      if (await inp.count() > 0) await inp.fill('theme');
    }, 'type theme in palette');
    await interact(page, 'palette-close', async () => { await page.keyboard.press('Escape'); }, 'close palette');
  }
  // Shortcuts modal
  await interact(page, 'modal-shortcuts', async () => {
    const b = page.locator('[data-testid="v2/open-shortcuts"]').first();
    if (await b.count()) await b.click(); else await page.keyboard.press('Control+/');
  }, 'open shortcuts help');
  await page.keyboard.press('Escape').catch(() => {});
  // File formats / profiles via menu command: try clicking menubar Tools menu items by text
  for (const label of ['File Formats', 'Profiles', 'Session Manager', 'Settings', 'Report', 'Script']) {
    const btn = page.getByRole('button', { name: new RegExp(label, 'i') }).first();
    if (await btn.count() > 0) {
      const vis = await btn.isVisible().catch(() => false);
      if (vis) await interact(page, `menubtn-${label.toLowerCase().replace(/\s+/g, '-')}`, async () => { await btn.click(); }, 'click menu-adjacent button ' + label);
      await page.keyboard.press('Escape').catch(() => {});
    }
  }

  // ---- G. Open each session kind and enumerate ----
  const kinds = ['text', 'folder', 'hex', 'table', 'merge', 'sync', 'media'];
  for (const kind of kinds) {
    // open via new session card if available else via evaluate openSession? Use keyboard? fallback: click home card
    await page.goto(BASE, { waitUntil: 'load' }).catch(() => {});
    await page.waitForTimeout(900);
    let opened = false;
    const card = page.locator(`[data-testid="v2/home-card-${kind}"]`).first();
    if (await card.count() > 0) { await card.click().catch(() => {}); opened = true; }
    else {
      const card2 = page.locator(`[data-testid="v2/new-session-card-${kind}"]`).first();
      if (await card2.count() > 0) { await page.keyboard.press('Control+o').catch(() => {}); await page.waitForTimeout(400); await card2.click().catch(() => {}); opened = true; }
    }
    // fallback: Ctrl+digit shortcut (1=text,2=folder,3=hex,4=table,5=media per shortcuts)
    if (!opened) {
      const digit = { text: '1', folder: '2', hex: '3', table: '4', media: '5' }[kind];
      if (digit) { await page.keyboard.press(`Control+${digit}`).catch(() => {}); }
    }
    await page.waitForTimeout(1200);
    await shot(page, `10-${kind}-view-initial`);
    // snapshot ax for this view
    const axv = await page.evaluate(() => {
      const out = [];
      document.querySelectorAll('button, input, select, textarea, [role="tab"], [role="menuitem"], [role="checkbox"], [role="switch"], [role="combobox"]').forEach(el => {
        const name = ((el.getAttribute('aria-label') || el.textContent || el.getAttribute('placeholder') || el.getAttribute('title') || '').trim().slice(0, 70).replace(/\s+/g, ' '));
        out.push({ tag: el.tagName.toLowerCase(), name, testid: el.getAttribute('data-testid') || '', disabled: el.disabled === true, vis: (() => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; })() });
      });
      return out;
    }).catch(() => []);
    fs.writeFileSync(path.join(OUT, `ax-${kind}.json`), JSON.stringify(axv, null, 1));
    rec(`view-${kind}-ax-count`, { note: `${kind} view interactive: ${axv.length}; testids: ` + axv.map(e => e.testid).filter(Boolean).slice(0, 60).join(','), err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: path.join(OUT, `10-${kind}-view-initial.png`) });

    // toolbar buttons in this view
    const tbs = await page.locator('[data-testid^="v2/toolbar-"]').all().catch(() => []);
    for (const b of tbs) {
      let tid = ''; try { tid = await b.getAttribute('data-testid'); } catch { continue; }
      const short = tid.replace('v2/toolbar-', '');
      const dis = await b.isDisabled().catch(() => false);
      await interact(page, `${kind}-toolbar-${short}`, async () => {
        if (await b.isDisabled()) throw new Error('disabled-in-view (no-op)');
        await b.click();
      }, `${kind} view toolbar ${short} disabled=${dis}`);
      await page.keyboard.press('Escape').catch(() => {});
    }
    // path bars
    for (const side of ['left', 'right']) {
      const sel = `[data-testid="v2/path-${side}"]`;
      if (await has(sel)) {
        await interact(page, `${kind}-path-${side}-type`, async () => {
          await page.locator(sel).first().fill(`/tmp/demo-${side}.txt`);
        }, `type into ${kind} ${side} path`);
        await interact(page, `${kind}-path-history-${side}`, async () => {
          const h = page.locator(`[data-testid="v2/path-history-${side}"]`).first();
          if (await h.count() === 0) throw new Error('no history btn');
          await h.click();
        }, `open ${kind} ${side} path history`);
        await page.keyboard.press('Escape').catch(() => {});
        if (await has(`[data-testid="v2/path-refresh-${side}"]`)) {
          await interact(page, `${kind}-path-refresh-${side}`, async () => { await page.locator(`[data-testid="v2/path-refresh-${side}"]`).first().click(); }, `refresh ${side}`);
        }
      }
    }
    // find overlay (Ctrl+F), prev/next section buttons via commands
    await interact(page, `${kind}-find-open`, async () => { await page.keyboard.press('Control+f'); }, `${kind} Ctrl+F find`);
    if (await has('[data-testid="v2/replace-input"]')) {
      await interact(page, `${kind}-replace-type`, async () => { await page.locator('[data-testid="v2/replace-input"]').first().fill('demo'); }, 'type replace');
    }
    for (const sel of ['v2/replace-one', 'v2/replace-all', 'v2/toggle-replace']) {
      if (await has(`[data-testid="${sel}"]`)) {
        await interact(page, `${kind}-${sel.replace('v2/', '')}`, async () => { await page.locator(`[data-testid="${sel}"]`).first().click(); }, `${kind} ${sel}`);
      }
    }
    await page.keyboard.press('Escape').catch(() => {});
    // folder-specific
    for (const sel of ['v2/folder-expand-all', 'v2/folder-collapse-all', 'v2/folder-select-diffs', 'v2/folder-select-orphans', 'v2/folder-filter-input', 'v2/folder-masks-input', 'v2/folder-rules-ok']) {
      const loc = page.locator(`[data-testid="${sel}"]`).first();
      if (await loc.count() > 0) {
        await interact(page, `${kind}-${sel.replace('v2/', '')}`, async () => {
          const tag = await loc.evaluate(e => e.tagName.toLowerCase());
          if (tag === 'input') await loc.fill('*.ts');
          else { if (await loc.isDisabled()) throw new Error('disabled (no-op)'); await loc.click(); }
        }, `${kind} folder ctrl ${sel}`);
        await page.keyboard.press('Escape').catch(() => {});
      }
    }
    // text rules tabs
    const rulesTabs = await page.locator('[data-testid^="v2/rules-tab-"], [data-testid^="v2/rules-align-"], [data-testid^="v2/folder-rules-tab-"], [data-testid^="v2/table-rules-tab-"], [data-testid^="v2/media-mode-"]').all().catch(() => []);
    for (const t of rulesTabs) {
      let tid = ''; try { tid = await t.getAttribute('data-testid'); } catch { continue; }
      await interact(page, `${kind}-ruletab-${tid.replace('v2/', '')}`, async () => { if (await t.isDisabled()) throw new Error('disabled'); await t.click(); }, `${kind} rules/media tab ${tid}`);
    }
    // copy-line buttons (first 2)
    for (const dir of ['copy-line-left-0', 'copy-line-right-0', 'copy-block-left-0', 'copy-block-right-0']) {
      const loc = page.locator(`[data-testid="v2/${dir}"]`).first();
      if (await loc.count() > 0) {
        await interact(page, `${kind}-${dir}`, async () => { if (await loc.isDisabled()) throw new Error('disabled'); await loc.click(); }, `${kind} ${dir}`);
      }
    }
    // detail pane copy
    for (const sel of ['v2/detail-copy-line-left', 'v2/detail-copy-line-right']) {
      if (await has(`[data-testid="${sel}"]`)) {
        await interact(page, `${kind}-${sel.replace('v2/', '')}`, async () => { await page.locator(`[data-testid="${sel}"]`).first().click(); }, `${kind} ${sel}`);
      }
    }
    // report export modal from toolbar/menu
    await interact(page, `${kind}-report-open`, async () => {
      const b = page.locator('[data-testid="v2/export-report"], [data-testid="v2/report-export-btn"]').first();
      if (await b.count() === 0) throw new Error('no report btn in view');
      await b.click();
    }, `${kind} open report`);
    if (await has('[data-testid="v2/report-modal"]')) {
      for (const fmt of ['html', 'csv', 'json', 'xml', 'pdf']) {
        const f = page.locator(`[data-testid="v2/report-format-${fmt}"]`).first();
        if (await f.count() > 0) await interact(page, `${kind}-report-fmt-${fmt}`, async () => { await f.click(); }, `${kind} report fmt ${fmt}`);
      }
      await interact(page, `${kind}-report-close`, async () => { await page.keyboard.press('Escape'); }, 'close report');
    }
    // close tab, back home
    await page.keyboard.press('Control+w').catch(() => {});
    await page.waitForTimeout(400);
  }

  // ---- H. reload banner / toast / error banner states ----
  await page.goto(BASE, { waitUntil: 'load' }).catch(() => {});
  await page.waitForTimeout(800);
  rec('console-errors', { note: errors.length ? errors.slice(0, 20).join(' || ') : 'no console/page errors observed', err: null, beforeUrl: BASE, afterUrl: BASE, lsChanged: false, overlay: '', screenshot: '' });

  fs.writeFileSync(path.join(OUT, 'results.json'), JSON.stringify(results, null, 1));
  await browser.close();
  console.log('DONE controls=' + results.length);
})();
