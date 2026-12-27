// The service worker: where a tapped notification leads, and what shows without a connection.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

/** Runs `sw.js` with these windows and this network. */
function worker({ windows = [], fetch, wait = () => {}, shown = [] } = {}) {
  const on = {};
  const opened = [];
  const self = {
    addEventListener: (name, handler) => (on[name] = handler),
    registration: { showNotification: async (title, { tag, silent }) => void shown.push([title, tag, silent]) },
    clients: { matchAll: async () => windows, openWindow: async (url) => void opened.push(new URL(url, 'https://coocoo.test/sw.js').href) },
  };
  vm.runInNewContext(readFileSync(new URL('../public/sw.js', import.meta.url), 'utf8'), { self, fetch, setTimeout: wait, Response, Error });
  const run = async (name, event) => {
    let result;
    on[name]({ ...event, waitUntil: (p) => (result = p), respondWith: (p) => (result = p) });
    return result;
  };
  return {
    opened,
    push: (payload) => run('push', { data: { json: () => payload } }),
    tap: (hash) => run('notificationclick', { notification: { close() {}, data: { hash } } }),
    load: (request) => run('fetch', { request: { mode: 'navigate', destination: 'document', ...request } }),
  };
}

test('a tapped notification opens the agent in Coocoo, not a hash of the worker', async () => {
  const sw = worker();
  await sw.tap('#/a/host/agent');
  await sw.tap(undefined);
  assert.deepEqual(sw.opened, ['https://coocoo.test/#/a/host/agent', 'https://coocoo.test/#/']);
});

test('that work goes on replaces the message about the limit without a sound', async () => {
  const shown = [];
  const sw = worker({ shown });
  await sw.push({ title: 'p: limit reached until 01:30', tag: 'quota:p' });
  await sw.push({ title: 'p: work goes on', tag: 'quota:p', silent: true });
  assert.deepEqual(shown, [['p: limit reached until 01:30', 'quota:p', false], ['p: work goes on', 'quota:p', true]]);
});

test('a window that is open is used; one that cannot come forward is not', async () => {
  const told = [];
  const window = (more) => ({ focus: async () => {}, postMessage: (m) => told.push(m.hash), ...more });
  const sw = worker({ windows: [window({ frameType: 'nested', postMessage: () => assert.fail('a frame') }), window({ navigate() {} })] });
  await sw.tap('#/a/h/1');
  assert.deepEqual([told, sw.opened], [['#/a/h/1'], []]);
  const stuck = worker({ windows: [window({ focus: async () => { throw new Error('no'); } })] });
  await stuck.tap('#/a/h/2');
  assert.deepEqual([told.length, stuck.opened], [1, ['https://coocoo.test/#/a/h/2']]);
});

test('without a connection a page says so', async () => {
  const says = async (options) => {
    const response = await worker(options).load();
    return [response.status, (await response.text()).includes('Coocoo cannot be reached')];
  };
  const answer = (status) => async () => new Response('page', { status });
  assert.deepEqual(await says({ fetch: async () => { throw new TypeError('offline'); } }), [503, true]);
  assert.deepEqual(await says({ fetch: () => new Promise(() => {}), wait: (f, _, e) => f(e) }), [503, true], 'no answer');
  assert.deepEqual(await says({ fetch: answer(502) }), [503, true], 'a proxy without Coocoo');
  assert.deepEqual(await says({ fetch: answer(200) }), [200, false]);
  assert.deepEqual(await says({ fetch: answer(500) }), [500, false], 'an answer of Coocoo');
  assert.equal(await worker().load({ mode: 'cors', destination: '' }), undefined, 'only pages');
  assert.equal(await worker().load({ destination: 'iframe' }), undefined);
});
