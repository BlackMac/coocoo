// Pictures of the Feed load when they are about to be seen and do not stay grey: `npm run test:browser`
// (what it needs: scroll.browser.mjs).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ENGINES, serve } from './page.mjs';

const POSTS = 30;
const page = `
  import { mount } from 'svelte';
  import '/src/app.css';
  import { fleet, key } from '/src/lib/fleet.svelte.ts';
  import FeedView from '/src/views/FeedView.svelte';
  const images = (n) => ['a', 'b'].map((x) => ({ name: n + x + '.png', alt: 'Picture ' + n + x, width: 1600, height: 1000 }));
  const entries = Array.from({ length: ${POSTS} }, (_, n) => ({ id: 'p' + n, hostId: 'h', projectId: 'shop', projectName: 'Shop', kind: 'feature', title: 'Post ' + n, text: 'All orders on one page.', images: images(n), at: Date.now() - n * 60_000, by: 'done', seenAt: 1 }));
  window.asked = [];
  fleet.call = async (method, p) => {
    if (method === 'feed.list') return { entries: structuredClone(entries), older: 0, new: [], unseen: 0 };
    if (method === 'pages.list') return [];
    if (/image/.test(method)) asked.push(p.name);
    return {};
  };
  fleet.send = () => {};
  fleet.api = { base: location.origin, token: 'secret' };
  fleet.homeId = 'h';
  fleet.hosts.h = { id: 'h', name: 'homebase', kind: 'local', online: true, version: '0' };
  fleet.projects[key('h', 'shop')] = { id: 'shop', hostId: 'h', name: 'Shop', path: '/', addedAt: 0 };
  fleet.conn = 'open';
  window.fleet = fleet;
  const app = document.getElementById('app');
  app.style = 'display: flex; height: 100vh';
  mount(FeedView, { target: app });`;
const APP = await serve(page);
/** The other places with pictures: “Needs you” and boards, chats, running pages, the Images tab. */
const PLACES = await serve(`
  import { mount } from 'svelte';
  import '/src/app.css';
  import { fleet, key } from '/src/lib/fleet.svelte.ts';
  import { cardFile, needPicture } from '/src/lib/files.svelte.ts';
  import Pictures from '/src/components/Pictures.svelte';
  import UserItem from '/src/agent/UserItem.svelte';
  import RunningPages from '/src/feed/RunningPages.svelte';
  import ImagesPanel from '/src/panels/ImagesPanel.svelte';
  const agent = { id: 'ada', hostId: 'h', title: 'Ada', cwd: '/', status: 'idle', createdAt: 0, lastActivityAt: 0, unread: false, pendingRequests: 0, subagents: 0 };
  const item = { id: 'i1', seq: 1, ts: 1, kind: 'user', text: 'Look', images: [{ name: '1-0.png', mime: 'image/png', size: 9, width: 800, height: 500 }] };
  fleet.call = async (method, p) => (method === 'agents.images' ? [item] : method === 'needs.picture' ? { mime: 'text/html', data: btoa('<p>A draft</p>') } : {});
  fleet.api = { base: location.origin, token: 'secret' };
  fleet.homeId = 'h';
  fleet.hosts.h = { id: 'h', name: 'homebase', kind: 'local', online: true, version: '0' };
  fleet.agents[key('h', 'ada')] = agent;
  fleet.conn = 'open';
  const at = (id) => { const el = document.createElement('section'); el.id = id; el.style = 'display: flex; flex-direction: column; min-height: 300px'; document.body.append(el); return el; };
  document.body.style.overflow = 'auto';
  const pictures = [{ source: cardFile('h', 'shop', 'c1', 'image', { name: 'board.png', mime: 'image/png', size: 9 }, 9), name: 'Board' }, { source: needPicture('h', 'n1', { name: 'n', mime: 'text/html' }), name: 'Draft' }];
  mount(Pictures, { target: at('board'), props: { pictures } });
  mount(UserItem, { target: at('chat'), props: { item, host: 'h', agentId: 'ada' } });
  mount(RunningPages, { target: at('running'), props: { pages: [{ id: 'p1', hostId: 'h', projectId: 'shop', projectName: 'Shop', name: 'Preview', url: 'http://127.0.0.1:1/', kind: 'preview', reach: 'host', since: 1, picture: 7 }] } });
  mount(ImagesPanel, { target: at('images'), props: { agent } });`);
const PICTURE = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');

for (const [engine, start] of ENGINES) {
  test(engine, async (t) => {
    const browser = await start();
    t.after(() => browser.close());
    /** The Feed on a phone; `answer(route, asked)` has the pictures. */
    const open = async (answer) => {
      const context = await browser.newContext({ viewport: { width: 390, height: 780 }, deviceScaleFactor: 2, hasTouch: true });
      const p = await context.newPage();
      p.setDefaultTimeout(8000);
      const asked = [];
      let [now, most] = [0, 0];
      await p.route('**/api/picture?*', async (route) => {
        const query = new URL(route.request().url()).searchParams;
        const one = { name: JSON.parse(query.get('params')).name, width: query.get('width'), token: route.request().headers().authorization };
        asked.push(one);
        most = Math.max(most, ++now);
        await answer(route, one, asked);
        now--;
      });
      await p.goto(APP);
      await p.locator('article').first().waitFor();
      return { p, asked, most: () => most, close: () => context.close() };
    };
    const ok = (route) => route.fulfill({ contentType: 'image/png', body: PICTURE });
    const loaded = (p, alt) => p.getByRole('img', { name: alt, exact: true });

    await t.test('only what is near is loaded, small, few at a time, and once', async () => {
      const { p, asked, most, close } = await open(async (route) => {
        await new Promise((done) => setTimeout(done, 100));
        await ok(route);
      });
      await loaded(p, 'Picture 0a').waitFor();
      await p.waitForTimeout(1000);
      assert.ok(asked.length >= 2 && asked.length <= 8, `${asked.length} of ${POSTS * 2}`);
      assert.ok(asked.every((a) => a.width === '960' && a.token === 'Bearer secret'));
      assert.ok(most() <= 3, `${most()} at a time`);
      await p.evaluate(() => document.getElementById('post-p29').scrollIntoView());
      await loaded(p, 'Picture 29a').waitFor();
      await p.waitForTimeout(500);
      assert.ok(asked.length < 20, `${asked.length}: what was scrolled past is not loaded`);
      assert.deepEqual(await p.evaluate(() => window.asked), [], 'nothing of it over the WebSocket');
      // Back, and the list loaded again: everything is still there.
      const before = asked.length;
      await p.evaluate(() => (fleet.feedChanges++, document.getElementById('post-p0').scrollIntoView()));
      await p.waitForTimeout(500);
      assert.equal(await loaded(p, 'Picture 0a').count(), 1);
      assert.equal(asked.length, before);
      await close();
    });

    await t.test('a tap opens the picture as it is', async () => {
      const { p, asked, close } = await open(ok);
      await p.getByRole('button', { name: 'Enlarge: Picture 0a' }).click();
      await p.getByRole('dialog').getByRole('img').waitFor();
      await p.getByRole('dialog').getByTitle('Loading the whole picture').waitFor({ state: 'detached' });
      assert.ok(asked.some((a) => a.name === '0a.png' && a.width === null));
      await close();
    });

    await t.test('what did not load says so and comes with a tap, or once the connection is back', async () => {
      let down = true;
      const { p, asked, close } = await open((route) => (down ? route.abort() : ok(route)));
      const first = p.getByRole('button', { name: 'Load again: Picture 0a' });
      await first.getByText('Tap to try again').waitFor();
      down = false;
      await first.click();
      await loaded(p, 'Picture 0a').waitFor();
      await p.evaluate(() => window.dispatchEvent(new Event('online')));
      await loaded(p, 'Picture 0b').waitFor({ timeout: 2000 });
      assert.ok(asked.length > 3);
      await close();
    });

    await t.test('another origin, as the desktop app: over the WebSocket, and only what is near', async () => {
      const { p, asked, close } = await open(ok);
      await p.evaluate((png) => {
        window.asked = [];
        const call = fleet.call;
        fleet.api = { base: 'http://127.0.0.1:1', token: 'secret' };
        fleet.call = (m, q) => (m === 'feed.image' ? (window.asked.push(q.name), Promise.resolve({ mime: 'image/png', data: png })) : call(m, q));
        document.getElementById('post-p15').scrollIntoView();
      }, PICTURE.toString('base64'));
      await loaded(p, 'Picture 15a').waitFor();
      const ws = await p.evaluate(() => window.asked);
      assert.ok(ws.includes('15a.png') && ws.length < 14, ws.join());
      assert.ok(!asked.some((a) => a.name === '15a.png'));
      await close();
    });

    await t.test('the other places load small ones too, and the whole one on a tap', async () => {
      const context = await browser.newContext({ viewport: { width: 390, height: 2000 } });
      const p = await context.newPage();
      p.setDefaultTimeout(8000);
      const asked = [];
      await p.route('**/api/picture?*', (route) => {
        const query = new URL(route.request().url()).searchParams;
        asked.push([query.get('method'), query.get('width'), query.get('version')].join(' '));
        return ok(route);
      });
      await p.goto(PLACES);
      for (const place of ['#board .thumb img', '#chat .th img', '#running .pic img', '#images .strip img', '#images .stage img']) await p.locator(place).waitFor();
      await p.locator('#board iframe').first().waitFor();
      assert.deepEqual([...new Set(asked)].sort(), ['agents.image  ', 'agents.image 320 ', 'agents.image 480 ', 'boards.cardImage 480 9', 'pages.image  7']);
      await p.getByTitle('Open Board').click();
      await p.getByRole('dialog').getByTitle('Loading the whole picture').waitFor({ state: 'detached' });
      assert.ok(asked.includes('boards.cardImage  9'));
      await context.close();
    });
  });
}
