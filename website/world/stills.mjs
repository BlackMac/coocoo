// Renders the still pictures of the scenes (public/assets/img/scene-*.webp) from the live world.
// node stills.mjs <page URL> <Chromium binary> [scene]; needs playwright-core and ImageMagick (see website/README.md).
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const [url, executablePath, only] = process.argv.slice(2);
const out = fileURLToPath(new URL('../public/assets/img/', import.meta.url));
const AT = [0.42, 1.95, 3.72, 6.5, 7.5, 8.6]; // of the story, scene by scene (SCENES in story.js)
const tmp = mkdtempSync(join(tmpdir(), 'stills-'));
const browser = await chromium.launch({ executablePath, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
for (const [name, width, height, scale] of [['wide', 1600, 1000, 1], ['tall', 420, 840, 2]]) {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: scale });
  await page.goto(`${url}?3d&capture`);
  await page.waitForFunction(() => window.coocooWorld);
  // The page's own words, labels and phone are real elements: only the picture is wanted here.
  for (const [n, at] of AT.entries()) {
    if (only && n !== +only) continue;
    await page.evaluate((n) => {
      const s = document.querySelectorAll('[data-scene]')[n], r = s.getBoundingClientRect();
      scrollTo({ top: !n ? 0 : r.top + scrollY + (r.height - innerHeight) / 2, behavior: 'instant' }); // held, half way
    }, n);
    await page.waitForTimeout(200);
    await page.evaluate((p) => {
      for (const e of document.querySelectorAll('nav, main, .labels, .pause')) e.style.visibility = 'hidden';
      for (const e of document.querySelectorAll('.away, .sheet, .scene')) e.style.visibility = 'hidden';
      window.coocooWorld.still(true);
      window.coocooWorld.draw(p, 7);
    }, at);
    const png = join(tmp, `${name}-${n}.png`);
    await page.screenshot({ path: png });
    await page.evaluate(() => { for (const e of document.querySelectorAll('nav, main, .labels, .pause, .away, .sheet, .scene')) e.style.visibility = ''; });
    execFileSync('convert', [png, '-quality', '78', '-define', 'webp:method=6', join(out, `scene-${n}-${name}.webp`)]);
  }
}
await browser.close();
rmSync(tmp, { recursive: true });
