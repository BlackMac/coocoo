// Running pages of several hosts as one list, and what this device can open: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { listed, opens, ownHost, reachText } from '../src/feed/pages.ts';

const page = (hostId, id, more = {}) => ({ hostId, id, projectId: 'p', projectName: 'Shop', name: id, url: 'http://10.0.0.5:8105/', kind: 'preview', reach: 'home', since: 1, ...more });

test('a page on 127.0.0.1 opens only on its own computer', () => {
  const p = page('a', 'x', { reach: 'host', url: 'http://127.0.0.1:5173/' });
  const phone = ownHost('a', false, '10.0.0.5');
  assert.deepEqual([opens(p, phone), reachText(p, phone, 'box')], [false, 'Only on box']);
  for (const own of [ownHost('a', false, 'localhost'), ownHost('a', true, 'tauri.localhost')]) assert.deepEqual([opens(p, own), reachText(p, own, 'box')], [true, 'This computer']);
  // Another host's 127.0.0.1 is not this one's.
  assert.equal(opens(page('b', 'y', { reach: 'host' }), ownHost('a', true, 'localhost')), false);
  assert.equal(opens(page('b', 'y'), phone), true);
});

test('the latest first; a page elsewhere that two hosts know is one', () => {
  const site = { reach: 'anywhere', url: 'https://shop.example.org/', kind: 'app' };
  const list = listed([page('a', 'old', { since: 1 }), page('a', 's1', { ...site, since: 2 }), page('b', 's2', { ...site, since: 3 }), page('b', 'same-port', { since: 4 })]);
  assert.deepEqual(list.map((p) => p.id), ['same-port', 's2', 'old']);
});
