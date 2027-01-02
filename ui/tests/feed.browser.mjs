// Comments in the Feed, in real browsers: `npm run test:browser` (what it needs: scroll.browser.mjs).
// SHOTS=<directory> keeps pictures of it.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ENGINES, serve } from './page.mjs';

const page = `
  import { mount } from 'svelte';
  import '/src/app.css';
  import { fleet, key } from '/src/lib/fleet.svelte.ts';
  import FeedView from '/src/views/FeedView.svelte';
  import Toasts from '/src/components/Toasts.svelte';
  const at = (min) => Date.now() - min * 60_000;
  const ada = { id: 'ada', title: 'Ada' };
  const entry = (id, min, more) => ({ id, hostId: 'h', projectId: 'shop', projectName: 'Shop', kind: 'feature', title: id, text: 'You see all orders of a customer on one page, with what is paid and what is not.', at: at(min), by: 'released', ref: 'v1.2.0', seenAt: at(1), ...more });
  const state = (window.feed = {
    sent: [],
    mode: 'ok',
    pages: {
      h: {
        entries: [
          entry('Orders on one page', 20),
          entry('Invoices as PDF', 60, { comments: [{ id: 'c1-long-enough', at: at(50), text: 'Nice, but the button is too small on my phone.', to: ada, replies: [{ id: 'r1', at: at(4), text: 'You are right. It is as tall as the others from the next release on.', by: ada }] }] }),
          entry('Alone', 90, { projectId: 'garden', projectName: 'Garden' }),
          entry('Umlauts are printed in the names of customers', 30, { kind: 'small' }),
          entry('The list no longer jumps', 35, { kind: 'small', comments: [{ id: 'c2-long-enough', at: at(5), text: 'Which list?', to: ada }] }),
        ],
        moves: true, older: 0, new: ['r1'], unseen: 0, replies: 1, to: { 'Orders on one page': ada, 'Invoices as PDF': ada, 'Umlauts are printed in the names of customers': ada, 'The list no longer jumps': ada },
      },
      old: { entries: [entry('From an older Coocoo', 120, { hostId: 'old', projectId: 'far', projectName: 'Far' })], older: 0, new: [], unseen: 0 },
    },
  });
  fleet.call = async (method, p, host) => {
    if (method === 'feed.list') return structuredClone(state.pages[host]);
    if (method === 'pages.list') return [];
    if (method === 'feed.move') {
      if (state.mode === 'down') throw new Error('homebase does not answer');
      const e = state.pages[host].entries.find((e) => e.id === p.id);
      Object.assign(e, { projectId: p.projectId, projectName: fleet.project(host, p.projectId).name });
      return structuredClone(e);
    }
    if (method !== 'feed.comment') return {};
    state.sent.push(p);
    if (state.mode === 'down') throw new Error('homebase does not answer');
    const e = state.pages[host].entries.find((e) => e.id === p.id);
    if (!e.comments?.some((c) => c.id === p.key)) (e.comments ??= []).push({ id: p.key, at: Date.now(), text: p.text, to: ada });
    if (state.mode === 'lost') throw new Error('connection lost');
    return structuredClone(e);
  };
  fleet.send = () => {};
  for (const [id, name] of [['h', 'homebase'], ['old', 'laptop']]) fleet.hosts[id] = { id, name, kind: 'local', online: true, version: '0' };
  for (const [host, id, name] of [['h', 'shop', 'Shop'], ['h', 'garden', 'Garden'], ['old', 'far', 'Far']]) fleet.projects[key(host, id)] = { id, hostId: host, name, path: '/', addedAt: 0 };
  fleet.agents[key('h', 'ada')] = { id: 'ada', hostId: 'h', projectId: 'shop', title: 'Ada', role: 'coordinator', cwd: '/', status: 'running', createdAt: 0, lastActivityAt: 0, unread: false, pendingRequests: 0, subagents: 0 };
  fleet.coordinators[key('h', 'shop')] = { projectId: 'shop', agentId: 'ada', enabled: true };
  fleet.conn = 'open';
  const app = document.getElementById('app');
  app.style = 'display: flex; height: 100vh';
  mount(FeedView, { target: app });
  mount(Toasts, { target: document.body });`;
const APP = await serve(page);

for (const [engine, start] of ENGINES) {
  test(engine, async (t) => {
    const browser = await start();
    t.after(() => browser.close());
    for (const phone of [false, true]) {
      const size = phone ? 'phone' : 'desktop';
      const open = async (theme = 'light') => {
        const context = await browser.newContext({ colorScheme: theme, ...(phone ? { viewport: { width: 390, height: 780 }, deviceScaleFactor: 2, hasTouch: true } : { viewport: { width: 1280, height: 800 } }) });
        const p = await context.newPage();
        p.setDefaultTimeout(8000);
        await p.goto(APP);
        await p.locator('article').first().waitFor();
        return p;
      };
      const post = (p, title) => p.locator(`[id="post-${title}"]`);
      const shot = async (p, name) => process.env.SHOTS && p.screenshot({ path: `${process.env.SHOTS}/${engine}-${size}-${name}.png` });

      await t.test(`${size}: a comment is sent and says who has it`, async () => {
        const p = await open();
        const orders = post(p, 'Orders on one page');
        await orders.getByRole('button', { name: 'Comment' }).click();
        const field = orders.getByRole('textbox');
        await field.fill('Like it.\nCan it print?');
        await orders.getByRole('button', { name: 'Send' }).click();
        await orders.getByText('Sent to Ada').waitFor();
        assert.equal(await field.inputValue(), '');
        assert.equal((await p.evaluate(() => feed.sent))[0].text, 'Like it.\nCan it print?');
        await orders.getByRole('button', { name: '1 comment' }).waitFor();
        await p.context().close();
      });

      await t.test(`${size}: two taps show an entry under another project, a third one takes it back`, async () => {
        for (const theme of ['light', 'dark']) {
          const p = await open(theme);
          const orders = post(p, 'Orders on one page');
          const whose = (name) => orders.getByRole('button', { name: `${name}: move to another project` });
          // A finger hits it, on the mark beside the name too.
          const box = await whose('Shop').boundingBox();
          await p.mouse.click(box.x - 25, box.y + 12);
          const dialog = p.getByRole('dialog');
          assert.deepEqual((await dialog.getByRole('listitem').allInnerTexts()).map((s) => s.trim()), ['Garden', 'Shop'], 'those of its host');
          await p.waitForTimeout(200);
          await shot(p, `move-${theme}`);
          await p.evaluate(() => (feed.mode = 'down'));
          await dialog.getByRole('button', { name: 'Garden' }).click();
          await p.getByText('homebase does not answer').waitFor();
          await p.evaluate(() => (feed.mode = 'ok'));
          await p.getByRole('button', { name: 'Dismiss' }).click();
          await dialog.getByRole('button', { name: 'Garden' }).click();
          await whose('Garden').waitFor();
          await p.getByText('Moved to Garden').waitFor();
          await p.waitForTimeout(200);
          await shot(p, `moved-${theme}`);
          await p.getByRole('button', { name: 'Garden', exact: true }).click();
          assert.equal(await orders.count(), 1, 'the filter follows');
          await p.getByRole('button', { name: 'All projects' }).click();
          await p.getByRole('button', { name: 'Undo' }).click();
          await whose('Shop').waitFor();
          // An older Coocoo cannot, so it is not offered.
          assert.equal(await post(p, 'From an older Coocoo').getByRole('button', { name: /move to/ }).count(), 0);
          if (phone) await p.getByRole('tab', { name: 'Small changes' }).click();
          await post(p, 'The list no longer jumps').getByRole('button', { name: 'Shop: move to another project' }).click();
          await dialog.getByRole('button', { name: 'Garden' }).click();
          await post(p, 'The list no longer jumps').getByRole('button', { name: 'Garden: move to another project' }).waitFor();
          await p.context().close();
        }
      });

      if (phone) {
        await t.test('phone: the keyboard hides neither the field nor the button', async () => {
          const p = await open();
          const invoices = post(p, 'Invoices as PDF');
          await invoices.getByRole('button', { name: '1 comment' }).click();
          await invoices.getByRole('textbox').click();
          await p.setViewportSize({ width: 390, height: 420 });
          await p.waitForTimeout(300);
          for (const el of [invoices.getByRole('textbox'), invoices.getByRole('button', { name: 'Send' })]) {
            const box = await el.boundingBox();
            assert.ok(box.y >= 0 && box.y + box.height <= 420, JSON.stringify(box));
          }
          await shot(p, 'keyboard');
          await p.context().close();
        });
      }

      await t.test(`${size}: what is not sent stays, also over a reload, and goes out once`, async () => {
        const p = await open();
        const orders = post(p, 'Orders on one page');
        await orders.getByRole('button', { name: 'Comment' }).click();
        await orders.getByRole('textbox').fill('Can it print?');
        await p.evaluate(() => (feed.mode = 'down'));
        await orders.getByRole('button', { name: 'Send' }).click();
        await orders.getByRole('alert').getByText('homebase does not answer').waitFor();
        await p.reload();
        await orders.getByRole('button', { name: 'Draft' }).click();
        assert.equal(await orders.getByRole('textbox').inputValue(), 'Can it print?');
        // It arrives, but nobody hears of it.
        await p.evaluate(() => (feed.mode = 'lost'));
        await orders.getByRole('button', { name: 'Send' }).click();
        await orders.getByRole('alert').waitFor();
        await p.evaluate(() => (feed.mode = 'ok'));
        await orders.getByRole('button', { name: 'Send' }).click();
        await orders.getByText('Sent to Ada').waitFor();
        const keys = await p.evaluate(() => feed.sent.map((s) => s.key));
        assert.equal(new Set(keys).size, 1);
        assert.equal(await orders.locator('li').count(), 1);
        await p.context().close();
      });

      await t.test(`${size}: a new reply is found, and who cannot take a comment is not offered one`, async () => {
        for (const theme of ['light', 'dark']) {
          const p = await open(theme);
          await shot(p, `closed-${theme}`);
          await p.getByRole('button', { name: 'New reply to your comment' }).click();
          const invoices = post(p, 'Invoices as PDF');
          await invoices.getByText('You are right.').waitFor();
          assert.match(await invoices.getByRole('link', { name: 'Ada' }).getAttribute('href'), /^#\/a\/h\/ada\?at=\d+$/);
          await post(p, 'Alone').getByRole('button', { name: 'Comment' }).click();
          await post(p, 'Alone').getByText('Garden has no coordinator').waitFor();
          assert.equal(await post(p, 'Alone').getByRole('textbox').count(), 0);
          assert.equal(await post(p, 'From an older Coocoo').getByRole('button').count(), 0);
          await p.evaluate(() => document.querySelector('[id="post-Invoices as PDF"]').scrollIntoView());
          await shot(p, `open-${theme}`);
          if (phone) await p.getByRole('tab', { name: 'Small changes' }).click();
          await post(p, 'The list no longer jumps').getByRole('button', { name: /comment/ }).click();
          await post(p, 'The list no longer jumps').getByText('Sent to Ada').waitFor();
          assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'nothing sticks out');
          await shot(p, `small-${theme}`);
          await p.context().close();
        }
      });
    }
  });
}
