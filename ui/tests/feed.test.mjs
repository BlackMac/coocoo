// The Feed of several hosts as one: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { byDay, dayName } from '../src/lib/days.ts';
import { merged, sourceKey } from '../src/feed/feed.ts';

const at = (day, hour) => new Date(2027, 0, day, hour).getTime();
const entry = (hostId, id, time, more = {}) => ({ hostId, id, at: time, projectId: 'p', projectName: 'Shop', kind: 'feature', title: id, by: 'merged', ...more });
const key = (e) => sourceKey(e, undefined);
const ids = (list) => list.map((e) => e.id);

test('the latest first; the same change told by two hosts is shown once, the earlier one', () => {
  const pr = { change: 'https://github.com/acme/shop/pull/1' };
  const list = [entry('a', 'orders', at(5, 9), pr), entry('b', 'all-orders', at(5, 8), pr), entry('b', 'printing', at(6, 8)), entry('a', 'Printing', at(6, 9))];
  assert.deepEqual(ids(merged(list, key)), ['printing', 'all-orders']);
});

test('one change may bring several things on one host, and lines beside a post on any', () => {
  const pr = { change: 'c1' };
  const list = [entry('a', 'orders', at(5, 9), pr), entry('a', 'invoices', at(5, 9), pr), entry('b', 'typo', at(5, 9), { ...pr, kind: 'small' })];
  assert.equal(merged(list, key).length, 3);
});

test('checkouts of one repository are one project, others with the same words are not', () => {
  const git = { git: { github: { repo: 'Acme/Shop' } } };
  assert.equal(sourceKey(entry('a', 'x', 0), { name: 'Shop', ...git }), sourceKey(entry('b', 'x', 0), { name: 'shop-copy', ...git }));
  const other = entry('b', 'orders', at(5, 9), { projectName: 'Garden' });
  assert.equal(merged([entry('a', 'orders', at(5, 9)), other], key).length, 2);
});

test('days', () => {
  const now = at(6, 12);
  const days = byDay([entry('a', '1', at(6, 1)), entry('a', '2', at(5, 23)), entry('a', '3', at(5, 1))]);
  assert.deepEqual(days.map((d) => ids(d.entries)), [['1'], ['2', '3']]);
  assert.deepEqual(days.map((d) => dayName(d.day, now)), ['Today', 'Yesterday']);
});
