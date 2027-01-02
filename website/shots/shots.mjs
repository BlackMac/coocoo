// Takes the screenshots of the app: the built interface with the invented fleet of data.mjs. No daemon runs.
// (cd ui && npm ci && npm run build), then: node shots.mjs website|readme <Chromium binary> [<built interface>]
//   website: public/assets/img/app-*.webp; readme: docs/screenshots/*-{dark,light}.webp
// The built interface is ui/dist unless given. Needs ImageMagick.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { board, byHost, chats, coordinators, diff, feed, fleetRole, hosts, icons, models, NOW, pictures, threads, unseen, week } from './data.mjs';

const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const { chromium } = createRequire(path('../../ui/package.json'))('playwright-core');
const [target, executablePath, built = path('../../ui/dist/')] = process.argv.slice(2);
const [dist, fonts] = [resolve(built), path('../public/assets/fonts/')];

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
/** What each method answers, from its parameters, the host asked and the page: its `fleet` and what it has done (`feedSeen`: hosts). */
const ANSWERS = {
  'system.hello': () => ({ protocol: 1, host: hosts[0], hosts }),
  'system.subscribe': none,
  'stats.watch': none,
  'stats.get': (_, h, { fleet }) => fleet[h].stats,
  'projects.list': (_, h, { fleet }) => fleet[h].projects,
  'projects.icon': ({ id }) => file(SVG, icons[id]),
  'agents.list': (_, h, { fleet }) => fleet[h].agents,
  'agents.get': ({ id }, h) => ({ summary: byHost[h].agents.find((a) => a.id === id), todos: [], queuedSteering: [], queuedFollowUp: [], queuedLiveSteered: 0, requests: [] }),
  'agents.timeline': ({ id }) => ({ items: chats[id], hasMore: false }),
  'agents.subagents': empty,
  'agents.models': () => models,
  'agents.commands': empty,
  'agents.usage': ({ provider }) => ({ provider, fetchedAt: NOW, windows: [], accounts: [] }),
  'agents.markRead': none,
  'boards.get': ({ projectId }) => (projectId === 'photo' ? board : { cards: [], sources: [], doneAction: 'commit' }),
  'browser.profiles': empty,
  'terminal.list': empty,
  'coordinators.list': (_, h) => coordinators(h),
  'fleet.get': (_, h, { fleet }) => (fleet === week ? { role: fleetRole } : {}),
  'improver.get': none,
  'intro.due': () => ({ due: false }),
  'intro.next': none,
  'forum.list': () => ({ threads, total: threads.length, partial: false }),
  'forum.settings': () => ({ enabled: true }),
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
  'git.log': ({ cwd }, h) => byHost[h].projects.filter((p) => p.path === cwd).map((p) => p.git.lastCommit),
  'insights.swarm': (_, h, { fleet }) => fleet[h].swarm,
  'pages.list': empty,
  'schedules.list': empty,
  'secrets.list': empty,
};
const problems = new Set();
const answer = (fleet) => (ws) => {
  const send = (frame) => ws.send(JSON.stringify(frame));
  const page = { fleet, feedSeen: new Set(), send };
  ws.onMessage((raw) => {
    const { id, method, params = {}, host = hosts[0].id } = JSON.parse(raw);
    if (!ANSWERS[method]) problems.add(`no answer for ${method} ${JSON.stringify(params)}`);
    const reply = ANSWERS[method] ? { result: ANSWERS[method](params, host, page) } : { error: { code: 'unknown_method', message: method } };
    send({ id, ...reply });
  });
};

// ─── Pictures ────────────────────────────────────────────────────────────────────────────────

const DESKTOP = { viewport: { width: 1360, height: 850 }, deviceScaleFactor: 2 };
const PHONE = { viewport: { width: 390, height: 780 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true };
const README = { ...DESKTOP, viewport: { width: 1280, height: 800 } };
/** Per target the directory, the colour schemes, the largest width, the colours of a frame (where the page around is as dark or
 *  light as the app) and the pictures: name, device, view, a text to wait for, and what differs: `fleet` (else `byHost`), `tab`
 *  and `panel` (width) of the side panel, `from` (the heading that stands at the top). */
const TARGETS = {
  website: [path('../public/assets/img/'), ['dark'], 2720, null, [
    ['app-overview', DESKTOP, '#/', 'Merge the pull request'],
    ['app-phone-needs', PHONE, '#/', 'Merge the pull request'],
  ]],
  readme: [path('../../docs/screenshots/'), ['dark', 'light'], 1920, { dark: '#3d444d', light: '#d1d9e0' }, [
    ['overview', README, '#/', 'Merge the pull request'],
    ['coordinator', README, '#/a/laptop/photo-lead', 'How far are we?', { tab: 'subagents', panel: 420 }],
    ['changes', README, '#/a/laptop/checkout', 'isPlanId'],
    ['board', README, '#/p/laptop/photo', 'Invoices by e-mail', { from: 'Board' }],
    ['feed', README, '#/feed', 'Guests can move their booking themselves'],
    ['swarm', README, '#/swarm', 'Swarm', { fleet: week }],
    ['phone-needs', PHONE, '#/', 'Merge the pull request'],
    ['phone-chat', PHONE, '#/a/laptop/photo-lead', 'How far are we?'],
  ]],
};
const [out, schemes, width, frame, shots] = TARGETS[target];
// The interface asks for Inter and JetBrains Mono, which this computer may not have: the homepage does.
const FONTS = [['Inter', 'Inter-4.1-latin'], ['JetBrains Mono', 'JetBrainsMono-2.304-latin']]
  .map(([family, file]) => `@font-face{font-family:'${family}';font-weight:100 900;src:url(/fonts/${file}.woff2)}`).join('');

const browser = await chromium.launch({ executablePath, args: ['--font-render-hinting=none'] }); // else letters stand unevenly
const tmp = mkdtempSync(join(tmpdir(), 'shots-'));
try {
  for (const [shot, device, hash, text, { fleet = byHost, tab = 'changes', panel = 610, from } = {}] of shots) {
    for (const colorScheme of schemes) {
      const name = schemes.length > 1 ? `${shot}-${colorScheme}` : shot;
      const context = await browser.newContext({ ...device, colorScheme, locale: 'en-GB', timezoneId: 'Europe/Berlin', serviceWorkers: 'block' });
      const page = await context.newPage();
      page.on('pageerror', (e) => problems.add(`${name}: ${e}`));
      page.on('console', (m) => ['error', 'warning'].includes(m.type()) && problems.add(`${name}: ${m.text()}`));
      await page.route((url) => url.origin !== origin, (route) => (problems.add(`${name}: asked for ${route.request().url()}`), route.abort()));
      await page.routeWebSocket(/\/ws\?/, answer(fleet));
      await page.clock.setFixedTime(NOW);
      await page.addInitScript((panel) => localStorage.setItem('coocoo.panel', JSON.stringify(panel)), { tab, width: panel, open: true });
      await page.goto(`${origin}/#token=example`);
      await page.addStyleTag({ content: FONTS });
      await page.getByText('Overview').first().waitFor({ state: 'attached' });
      await page.evaluate((h) => (location.hash = h), hash);
      await page.getByText(text).last().waitFor();
      await page.evaluate(() => document.fonts.ready);
      if (from) await page.getByRole('heading', { name: from }).evaluate((h) => ((h.style.scrollMarginTop = '20px'), h.scrollIntoView()));
      await page.waitForTimeout(hash === '#/swarm' ? 6000 : 500); // the chat scrolls to its end, meters fill, the swarm settles
      const png = join(tmp, `${name}.png`);
      await page.screenshot({ path: png, animations: 'disabled' });
      execFileSync('convert', [png, '-resize', `${width}x>`, ...(frame ? ['-shave', '2x2', '-bordercolor', frame[colorScheme], '-border', '2'] : []), '-quality', '82', '-define', 'webp:method=6', join(out, `${name}.webp`)]);
      await context.close();
    }
  }
} finally {
  await browser.close();
  server.close();
  rmSync(tmp, { recursive: true });
}
for (const p of problems) console.error(p);
process.exitCode = problems.size ? 1 : 0;
