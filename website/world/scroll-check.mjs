// Finds places where scrolling a little changes nothing one can see.
// node scroll-check.mjs <page URL> <Chromium binary> [width height] [--all]; needs playwright-core.
//
// Goes down the page in steps of 100 px, a small swipe or one notch of a wheel. The clock of the 3D world stands
// still, so what differs between two pictures comes from the scrolling, not from the running animation. A step is
// dead when the words move less than 10 px and less than 12 % of the picture changes. Exit code 1 if there are any.
import { chromium } from 'playwright-core';

const args = process.argv.slice(2), all = args.includes('--all');
const [url, executablePath, width = 390, height = 664] = args.filter((a) => a !== '--all');
const STEP = 100;
const browser = await chromium.launch({ executablePath, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
const page = await browser.newPage({ viewport: { width: +width, height: +height } });
const eye = await browser.newPage(); // compares the pictures
await eye.evaluate(() => {
  let last = null;
  window.compare = async (png) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
    const canvas = new OffscreenCanvas(bitmap.width >> 1, bitmap.height >> 1), c = canvas.getContext('2d', { willReadFrequently: true });
    c.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    const now = c.getImageData(0, 0, canvas.width, canvas.height).data, before = last;
    last = now;
    if (!before) return 100;
    let n = 0;
    for (let i = 0; i < now.length; i += 4) if (Math.max(Math.abs(now[i] - before[i]), Math.abs(now[i + 1] - before[i + 1]), Math.abs(now[i + 2] - before[i + 2])) > 20) n++;
    return (n / (now.length / 4)) * 100;
  };
});

await page.goto(`${url}?3d&capture`);
await page.waitForFunction(() => window.coocooWorld);
await page.waitForTimeout(3200); // the sentence is typed
const { end, plain } = await page.evaluate(() => ({
  end: document.documentElement.scrollHeight - innerHeight,
  plain: [...document.querySelectorAll('.sheet')].map((e) => { const r = e.getBoundingClientRect(); return [r.top + scrollY, r.bottom + scrollY - innerHeight]; }),
}));
const dead = [];
let before = null, steps = 0;
for (let y = 0; y <= end; y += STEP) {
  if (plain.some(([a, b]) => y > a + STEP && y < b - STEP)) { before = null; continue; } // an ordinary page
  const now = await page.evaluate((top) => {
    scrollTo({ top, behavior: 'instant' });
    const at = coocooWorld.frame(), words = {};
    document.querySelectorAll('h1, h2, h3, li, dt, dd, .say, .tech, .strip, .lead, .phone, .cta, .meta').forEach((e, i) => {
      const r = e.getBoundingClientRect();
      if (r.bottom < 60 || r.top > innerHeight || !r.height) return;
      let seen = 1;
      for (let x = e; x && x !== document.body; x = x.parentElement) { const s = getComputedStyle(x); seen *= s.visibility === 'hidden' ? 0 : s.opacity; }
      if (seen > 0.35) words[i] = r.top;
    });
    return { at, words };
  }, y);
  const changed = await eye.evaluate((png) => compare(png), (await page.screenshot()).toString('base64'));
  if (before) {
    const moves = Object.keys(now.words).filter((k) => k in before.words).map((k) => before.words[k] - now.words[k]).sort((a, b) => a - b);
    const moved = moves.length ? moves[moves.length >> 1] : null, still = Math.abs(moved ?? 0) < 10 && changed < 12;
    steps++;
    if (still) dead.push(y - STEP);
    if (all || still) console.log(`${String(y - STEP).padStart(6)} px  story ${before.at.toFixed(2)}  words ${moved === null ? 'none' : `${moved.toFixed(0)} px`}  picture ${changed.toFixed(1)} %${still ? '  DEAD' : ''}`);
  }
  before = now;
}
console.log(`${width}×${height}: ${dead.length} of ${steps} steps dead`);
await browser.close();
process.exitCode = dead.length ? 1 : 0;
