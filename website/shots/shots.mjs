// Takes the screenshots of the app (public/assets/img/app-*.webp): the built interface with the invented fleet of data.mjs.
// (cd ui && npm ci && npm run build), then: node shots.mjs <Chromium binary> [<built interface>]; needs ImageMagick.
// The built interface is ui/dist unless given; one without the Feed gets no pictures of it. No daemon runs.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { byHost, chats, coordinators, diff, feed, hosts, icons, models, NOW, pictures, unseen } from './data.mjs';

const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const { chromium } = createRequire(path('../../ui/package.json'))('playwright-core');
const [executablePath, built = path('../../ui/dist/')] = process.argv.slice(2);
const [dist, fonts, out] = [resolve(built), path('../public/assets/fonts/'), path('../public/assets/img/')];

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.woff2': 'font/woff2', '.webmanifest': 'application/manifest+json' };
const server = createServer(async (req, res) => {
  const file = normalize(new URL(req.url, 'http://x').pathname).replace(/\/$/, '/index.html');
  try {
    const body = await readFile(file.startsWith('/fonts/') ? join(fonts, file.slice(7)) : join(dist, file));
    res.writeHead(200, { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' }).end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const origin = `http://127.0.0.1:${server.address().port}`;

// ─── The daemon's answers ────────────────────────────────────────────────────────────────────

const none = () => ({});
const empty = () => [];
const file = (mime, text) => ({ mime, data: Buffer.from(text).toString('base64') });
const SVG = 'image/svg+xml';
/** What each method answers, from its parameters, the host asked and what the page has done (`feedSeen`: hosts). */
const ANSWERS = {
  'system.hello': () => ({ protocol: 1, host: hosts[0], hosts }),
  'system.subscribe': none,
  'stats.watch': none,
  'stats.get': (_, h) => byHost[h].stats,
  'projects.list': (_, h) => byHost[h].projects,
  'projects.icon': ({ id }) => file(SVG, icons[id]),
  'agents.list': (_, h) => byHost[h].agents,
  'agents.get': ({ id }, h) => ({ summary: byHost[h].agents.find((a) => a.id === id), todos: [], queuedSteering: [], queuedFollowUp: [], queuedLiveSteered: 0, requests: [] }),
  'agents.timeline': ({ id }) => ({ items: chats[id], hasMore: false }),
  'agents.models': () => models,
  'agents.commands': empty,
  'agents.usage': ({ provider }) => ({ provider, fetchedAt: NOW, windows: [], accounts: [] }),
  'agents.markRead': none,
  'boards.get': () => ({ cards: [], sources: [], doneAction: 'commit' }),
  'browser.profiles': empty,
  'terminal.list': empty,
  'coordinators.list': (_, h) => coordinators(h),
  'fleet.get': none,
  'improver.get': none,
  'intro.due': () => ({ due: false }),
  'insights.track': none,
  'feed.list': ({ limit = 100 }, h, { feedSeen }) => {
    const entries = feed.filter((e) => e.hostId === h).map((e) => (unseen.includes(e.id) && !feedSeen.has(h) ? e : { ...e, seenAt: NOW }));
    const fresh = entries.filter((e) => unseen.includes(e.id));
    return { entries: entries.slice(0, limit), older: Math.max(0, entries.length - limit), new: fresh.map((e) => e.id), unseen: fresh.filter((e) => e.kind === 'feature' && !e.seenAt).length };
  },
  'feed.image': ({ name }) => file(SVG, pictures[name]),
  'feed.check': none,
  'feed.seen': (_, h, { feedSeen, send }) => {
    feedSeen.add(h);
    send({ event: 'feed.changed', host: h, data: { unseen: 0 } });
    return {};
  },
  'needs.list': (_, h) => ({ needs: byHost[h].needs, later: {}, asks: true }),
  'needs.check': none,
  'quota.usage': empty,
  'git.diff': () => diff,
};
const problems = new Set();
function answer(ws) {
  const send = (frame) => ws.send(JSON.stringify(frame));
  const page = { feedSeen: new Set(), send };
  ws.onMessage((raw) => {
    const { id, method, params = {}, host = hosts[0].id } = JSON.parse(raw);
    if (!ANSWERS[method]) problems.add(`no answer for ${method} ${JSON.stringify(params)}`);
    const reply = ANSWERS[method] ? { result: ANSWERS[method](params, host, page) } : { error: { code: 'unknown_method', message: method } };
    send({ id, ...reply });
  });
}

// ─── Pictures ────────────────────────────────────────────────────────────────────────────────

const DESKTOP = { viewport: { width: 1360, height: 850 }, deviceScaleFactor: 2 };
const PHONE = { viewport: { width: 390, height: 780 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true };
const SHOTS = [
  ['app-overview', DESKTOP, '#/', 'Merge the pull request'],
  ['app-changes', DESKTOP, '#/a/laptop/checkout', 'isPlanId(planId)'],
  ['app-phone-needs', PHONE, '#/', 'Merge the pull request'],
  ['app-phone-chat', PHONE, '#/a/laptop/photo-lead', 'One thing is left for you'],
  ['app-feed', DESKTOP, '#/feed', 'Guests can move'],
  ['app-phone-feed', PHONE, '#/feed', 'Guests can move'],
];
// The interface asks for Inter and JetBrains Mono, which this computer may not have: the homepage does.
const FONTS = [['Inter', 'Inter-4.1-latin'], ['JetBrains Mono', 'JetBrainsMono-2.304-latin']]
  .map(([family, file]) => `@font-face{font-family:'${family}';font-weight:100 900;src:url(/fonts/${file}.woff2)}`).join('');

const browser = await chromium.launch({ executablePath, args: ['--font-render-hinting=none'] }); // else letters stand unevenly
const tmp = mkdtempSync(join(tmpdir(), 'shots-'));
try {
  for (const [name, device, hash, text] of SHOTS) {
    const context = await browser.newContext({ ...device, colorScheme: 'dark', locale: 'en-GB', timezoneId: 'Europe/Berlin', serviceWorkers: 'block' });
    const page = await context.newPage();
    page.on('pageerror', (e) => problems.add(`${name}: ${e}`));
    page.on('console', (m) => ['error', 'warning'].includes(m.type()) && problems.add(`${name}: ${m.text()}`));
    await page.route((url) => url.origin !== origin, (route) => (problems.add(`${name}: asked for ${route.request().url()}`), route.abort()));
    await page.routeWebSocket(/\/ws\?/, answer);
    await page.clock.setFixedTime(NOW);
    await page.addInitScript(() => localStorage.setItem('coocoo.panel', JSON.stringify({ tab: 'changes', width: 610, open: true })));
    await page.goto(`${origin}/#token=example`);
    await page.addStyleTag({ content: FONTS });
    await page.getByText('Needs you').first().waitFor();
    if (hash === '#/feed' && !(await page.locator('a[href="#/feed"]').count())) {
      console.error(`${name}: this interface has no Feed, picture left as it is`);
      await context.close();
      continue;
    }
    await page.evaluate((h) => (location.hash = h), hash);
    await page.getByText(text).last().waitFor();
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(500); // the chat scrolls to its end, meters fill
    const png = join(tmp, `${name}.png`);
    await page.screenshot({ path: png, animations: 'disabled' });
    execFileSync('convert', [png, '-quality', '82', '-define', 'webp:method=6', join(out, `${name}.webp`)]);
    await context.close();
  }
} finally {
  await browser.close();
  server.close();
  rmSync(tmp, { recursive: true });
}
for (const p of problems) console.error(p);
process.exitCode = problems.size ? 1 : 0;
