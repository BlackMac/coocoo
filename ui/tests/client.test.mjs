// A connection that is gone without a word, as after a phone slept or changed its network: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';

const page = new EventTarget();
globalThis.window = new EventTarget();
globalThis.document = Object.assign(page, { visibilityState: 'visible' });
const { Client } = await import('../src/lib/client.ts');

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const sockets = [];
  globalThis.WebSocket = class {
    static OPEN = 1;
    readyState = 1;
    sent = [];
    answers = true;
    constructor() {
      sockets.push(this);
    }
    send(text) {
      const { id, method } = JSON.parse(text);
      this.sent.push(method);
      if (this.answers && method !== 'agents.prompt') this.onmessage({ data: JSON.stringify({ id, result: {} }) });
    }
    close() {}
  };
  const client = new Client('ws://x/ws', 't');
  client.connect();
  sockets[0].onopen();
  t.after(() => client.close());
  return { client, sockets };
}

test('awake again over a dead connection: what waits fails soon and a new one is made', async (t) => {
  const { client, sockets } = setup(t);
  sockets[0].answers = false;
  const waits = assert.rejects(client.call('feed.list', {}), { code: 'unavailable' });
  page.dispatchEvent(new Event('visibilitychange'));
  t.mock.timers.tick(6000);
  await waits;
  assert.equal(sockets.length, 2);
  sockets[1].onopen();
  assert.equal(client.state, 'open');
});

test('nothing comes for long although nobody slept: the same', async (t) => {
  const { client, sockets } = setup(t);
  sockets[0].answers = false;
  client.call('feed.list', {}).catch(() => {});
  client.call('agents.prompt', {}, { timeout: 120_000 }).catch(() => {});
  t.mock.timers.tick(30_000);
  t.mock.timers.tick(15_000);
  assert.equal(sockets.length, 2);
});

test('a live connection stays, also while one answer takes minutes', (t) => {
  const { client, sockets } = setup(t);
  client.call('agents.prompt', {}, { timeout: 600_000 }).catch(() => {});
  for (let s = 0; s < 300; s += 5) {
    if (s % 20 === 0) window.dispatchEvent(new Event('online'));
    t.mock.timers.tick(5000);
  }
  assert.equal(sockets.length, 1);
  assert.equal(client.state, 'open');
});
