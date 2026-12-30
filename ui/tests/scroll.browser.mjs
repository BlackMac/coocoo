// The chat scrolls when the user wants it to and follows its end otherwise, in real browsers: `npm run test:browser`.
// Needs Chrome and Playwright's WebKit (`npx playwright-core install webkit`; `WEBKIT=<path>` takes another one).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { chromium, webkit } from 'playwright-core';
import { createServer } from 'vite';

// The app's own index.html with one chat, whose daemon is made up.
const page = `
  import { mount } from 'svelte';
  import '/src/app.css';
  import { fleet, key } from '/src/lib/fleet.svelte.ts';
  import AgentView from '/src/views/AgentView.svelte';
  const TOTAL = 400;
  const words = (n) => 'Some words of an answer that wrap on every screen. '.repeat(n);
  const make = (seq) => {
    const item = { seq, id: 'i' + seq, ts: 1e12 + seq * 1000 };
    if (seq % 7 === 0) return { ...item, kind: 'user', text: 'Question ' + seq };
    if (seq % 3 === 0) return { ...item, kind: 'tool', tool: { name: 'bash', status: 'ok', args: { command: 'ls ' + seq } } };
    return { ...item, kind: 'assistant', text: 'Answer ' + seq + '\\n\\n' + words(3 + (seq * 5) % 17) };
  };
  fleet.call = async (method, p) => {
    if (method !== 'agents.timeline') return new Promise(() => {});
    await new Promise((done) => setTimeout(done, 200));
    const end = p.before ?? TOTAL, from = Math.max(0, end - p.limit);
    return { items: Array.from({ length: end - from }, (_, i) => make(from + i)), hasMore: from > 0 };
  };
  const agent = { id: 'a', hostId: 'h', title: 'Agent', cwd: '/', status: 'running', createdAt: 1e12, lastActivityAt: 1e12, unread: false, pendingRequests: 0, subagents: 0 };
  fleet.agents[key('h', 'a')] = agent;
  const app = document.getElementById('app');
  app.style = 'display: flex; height: 100vh';
  mount(AgentView, { target: app, props: { host: 'h', id: 'a' } });
  const timeline = fleet.timeline('h', 'a');
  const el = () => document.querySelector('.scroller');
  let next = TOTAL, timer;
  window.chat = {
    timeline,
    push: (item) => (timeline.upsert({ seq: next, id: 'i' + next, ts: 1e12 + next * 1000, ...item }), next++),
    /** Text and tool calls, faster than any agent writes. */
    write(ms = 16) {
      let id, n = 0;
      timer = setInterval(() => {
        if (n++ % 40 === 0) {
          chat.push({ kind: 'tool', tool: { name: 'bash', status: 'ok', args: { command: 'x' } } });
          id = 'i' + chat.push({ kind: 'assistant', text: '' });
        }
        timeline.delta(id, words(1) + '\\n\\n');
      }, ms);
    },
    stop: () => clearInterval(timer),
    end: () => el().scrollHeight - el().clientHeight - el().scrollTop,
    top: () => el().scrollTop,
    follows: () => !document.querySelector('.jump'),
    /** An item in the middle of the view, and how far down it is. */
    mark() {
      const box = el().getBoundingClientRect();
      const items = [...el().firstElementChild.children];
      this.seen = items.find((i) => i.getBoundingClientRect().bottom > box.top + box.height / 2);
      return this.where();
    },
    where() { return this.seen.isConnected && this.seen.getBoundingClientRect().top; },
  };`;
const vite = await createServer({
  configFile: false,
  logLevel: 'silent',
  appType: 'custom',
  define: { __APP_VERSION__: '"0"' },
  server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
  plugins: [
    svelte(),
    {
      name: 'chat-page',
      resolveId: (id) => (id === '/test/page.js' ? id : undefined),
      load: (id) => (id === '/test/page.js' ? page : undefined),
      configureServer(server) {
        server.middlewares.use(async (req, res, next) => {
          if (new URL(req.url, 'http://x').pathname !== '/') return next();
          res.setHeader('content-type', 'text/html');
          res.end(await server.transformIndexHtml('/', readFileSync('index.html', 'utf8').replace('/src/main.ts', '/test/page.js')));
        });
      },
    },
  ],
});
await vite.listen();
const APP = `http://127.0.0.1:${vite.httpServer.address().port}/`;
after(() => vite.close());

/** Ways to scroll up, each by more than 200 px. */
const wheel = (step, times) => async (p) => {
  for (let i = 0; i < times; i++) {
    await p.mouse.wheel(0, -step);
    await p.waitForTimeout(16);
  }
};
const WAYS = {
  'one turn of the wheel': wheel(400, 1),
  'a trackpad': wheel(8, 50),
  async keyboard(p) {
    await p.mouse.click(5, 300);
    await p.keyboard.press('PageUp');
  },
  async scrollbar(p) {
    const box = await p.locator('.scroller').boundingBox();
    const [x, y] = [box.x + box.width - 5, box.y + box.height - 24];
    await p.mouse.move(x, y);
    await p.mouse.down();
    for (let i = 1; i <= 20; i++) {
      await p.mouse.move(x, y - i * 3);
      await p.waitForTimeout(16);
    }
    await p.mouse.up();
  },
  async finger(p) {
    const cdp = await p.context().newCDPSession(p);
    const touch = (type, ...touchPoints) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints });
    await touch('touchStart', { x: 200, y: 200 });
    for (let y = 205; y <= 500; y += 8) {
      await touch('touchMove', { x: 200, y });
      await p.waitForTimeout(16);
    }
    await touch('touchEnd');
  },
};

for (const [engine, start] of [
  ['Chrome', () => chromium.launch({ channel: 'chrome', ignoreDefaultArgs: ['--hide-scrollbars'] })],
  ['WebKit', () => webkit.launch({ executablePath: process.env.WEBKIT })],
]) {
  test(engine, async (t) => {
    const browser = await start();
    t.after(() => browser.close());
    for (const phone of [false, true]) {
      const size = phone ? 'phone' : 'desktop';
      const open = async () => {
        const context = await browser.newContext(phone ? { viewport: { width: 390, height: 780 }, hasTouch: true } : { viewport: { width: 1280, height: 800 } });
        const p = await context.newPage();
        await p.goto(APP);
        await p.waitForFunction(() => window.chat?.timeline.loaded && chat.top() > 1000 && chat.end() < 2);
        await p.waitForTimeout(300);
        await p.mouse.move(150, 300);
        return p;
      };
      const ways = ['one turn of the wheel', 'a trackpad', 'keyboard', ...(engine === 'Chrome' ? [phone ? 'finger' : 'scrollbar'] : [])];

      for (const way of ways) {
        await t.test(`${size}: ${way} scrolls up while the agent writes`, async () => {
          const p = await open();
          // Chrome drops a drag of the scrollbar when the content grows with every frame, in any page.
          await p.evaluate((ms) => chat.write(ms), way === 'scrollbar' ? 40 : 16);
          await p.waitForTimeout(300);
          await WAYS[way](p);
          await p.waitForTimeout(500);
          const [follows, end, at, seq] = await p.evaluate(() => [chat.follows(), chat.end(), chat.mark(), chat.timeline.items.at(-1).seq]);
          assert.equal(follows, false);
          assert.ok(end > 200, `${end} px from the end`);
          await p.waitForTimeout(1500);
          assert.ok(Math.abs((await p.evaluate(() => chat.where())) - at) < 2, 'what is read stays in its place');
          assert.ok((await p.evaluate(() => chat.timeline.items.at(-1).seq)) > seq, 'the agent still writes');

          await p.click('.jump');
          await p.waitForFunction(() => chat.follows() && chat.end() < 100);
          await p.waitForTimeout(300);
          await p.evaluate(() => chat.stop());
          await p.waitForTimeout(100);
          assert.deepEqual(await p.evaluate(() => [chat.follows(), chat.end() < 2]), [true, true]);
          await p.context().close();
        });
      }

      await t.test(`${size}: scrolling back to the end follows again`, async () => {
        const p = await open();
        await wheel(100, 5)(p);
        await p.waitForFunction(() => !chat.follows());
        await wheel(-100, 8)(p);
        await p.waitForFunction(() => chat.follows());
        await p.evaluate(() => chat.push({ kind: 'assistant', text: 'New. '.repeat(500) }));
        await p.waitForFunction(() => chat.end() < 2);
        await p.context().close();
      });

      await t.test(`${size}: growing content that throws the view back is not the user`, async () => {
        const p = await open();
        for (const top of [0, 500]) {
          // What WebKit on macOS does by itself now and then.
          await p.evaluate((top) => {
            chat.push({ kind: 'assistant', text: 'New. '.repeat(500) });
            return new Promise((done) =>
              setTimeout(() => {
                chat.push({ kind: 'assistant', text: 'More. '.repeat(500) });
                queueMicrotask(() => done((document.querySelector('.scroller').scrollTop = top)));
              }, 100),
            );
          }, top);
          await p.waitForTimeout(250);
          assert.deepEqual(await p.evaluate(() => [chat.follows(), chat.end() < 2]), [true, true]);
        }
        await p.context().close();
      });

      await t.test(`${size}: the end stays in view when a fold closes or the composer changes`, async () => {
        const p = await open();
        const stays = async (what) => {
          await p.waitForTimeout(250);
          assert.deepEqual(await p.evaluate(() => [chat.follows(), chat.end() < 2]), [true, true], what);
        };
        await p.evaluate(() => {
          window.from = chat.push({ kind: 'user', text: 'Reports' });
          for (let i = 0; i < 6; i++) chat.push({ kind: 'assistant', text: 'Long. '.repeat(400) });
        });
        await stays('new items');
        await p.evaluate(() => chat.push({ kind: 'assistant', text: 'Noted', quiet: { from: window.from, since: 1e12, reports: 1 } }));
        await stays('a fold closes');
        assert.equal(await p.locator('.fold').count(), 1);

        const box = p.locator('textarea');
        await box.fill('A line\n'.repeat(7));
        await stays('seven lines');
        await box.press('End');
        await box.pressSequentially('more', { delay: 30 });
        await stays('typing in a tall composer');
        // The text goes and the agent writes, both before the browser draws again.
        await box.evaluate((ta) => {
          ta.value = '';
          ta.dispatchEvent(new Event('input', { bubbles: true }));
          setTimeout(() => chat.push({ kind: 'assistant', text: 'Next. '.repeat(100) }));
        });
        await stays('emptied');
        await p.setViewportSize({ width: phone ? 390 : 1280, height: 420 });
        await stays('keyboard shown');
        await p.setViewportSize({ width: phone ? 390 : 1280, height: 780 });
        await stays('keyboard gone');

        await wheel(100, 5)(p);
        await p.waitForFunction(() => !chat.follows());
        await box.fill('Go on');
        await box.press('Enter');
        await p.waitForFunction(() => chat.follows() && chat.end() < 2);
        await p.context().close();
      });

      await t.test(`${size}: older messages come in above what is read, also while the agent writes`, async () => {
        const p = await open();
        await p.waitForTimeout(600); // At rest a scroll without any input counts, too.
        await p.evaluate(() => {
          document.querySelector('.scroller').scrollTop = 310;
        });
        await p.waitForTimeout(300);
        await p.evaluate(() => chat.write());
        const at = await p.evaluate(async () => {
          document.querySelector('.scroller').scrollTop = 290;
          await new Promise((done) => setTimeout(done, 100)); // Items that come near get their height.
          return chat.timeline.loading && chat.mark();
        });
        await p.waitForFunction(() => chat.timeline.items[0].seq < 280);
        await p.waitForTimeout(300);
        await p.evaluate(() => chat.stop());
        const now = await p.evaluate(() => chat.where());
        assert.ok(Math.abs(now - at) < 5, `${at} → ${now}`);
        await p.context().close();
      });
    }
  });
}
