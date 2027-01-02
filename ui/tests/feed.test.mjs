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

test('moved to another project, it does not bring out what another host told about the same change', () => {
  const pr = { change: 'https://github.com/acme/shop/pull/1' };
  const moved = { ...pr, projectId: 'q', projectName: 'Garden' };
  const list = [entry('a', 'orders', at(5, 8), moved), entry('b', 'all-orders', at(5, 9), pr), entry('a', 'typo', at(5, 8), { ...moved, kind: 'small' }), entry('b', 'Typo', at(5, 9), { ...pr, kind: 'small' })];
  assert.deepEqual(ids(merged(list, key)).sort(), ['orders', 'typo']);
});

test('days', () => {
  const now = at(6, 12);
  const days = byDay([entry('a', '1', at(6, 1)), entry('a', '2', at(5, 23)), entry('a', '3', at(5, 1))]);
  assert.deepEqual(days.map((d) => ids(d.entries)), [['1'], ['2', '3']]);
  assert.deepEqual(days.map((d) => dayName(d.day, now)), ['Today', 'Yesterday']);
});

test('what was said about a post that is not the one shown stands at the shown one', () => {
  const pr = { change: 'https://github.com/acme/shop/pull/1' };
  const said = (id, time) => ({ id, at: time, text: id, to: { id: 'c', title: 'C' }, replies: [{ id: `${id}-r`, at: time, text: 'Yes', by: { id: 'c', title: 'C' } }] });
  const list = [entry('b', 'orders', at(5, 8), { ...pr, comments: [said('late', at(7, 9))] }), entry('a', 'all-orders', at(5, 9), { ...pr, comments: [said('early', at(6, 9))] })];
  const [shown, ...more] = merged(list, key);
  assert.deepEqual([shown.hostId, more.length, shown.comments.map((c) => c.id)], ['b', 0, ['early', 'late']]);
  // Their chats are where the agents are.
  assert.deepEqual(shown.comments.map((c) => [c.to.hostId, c.replies[0].by.hostId]), [['a', 'a'], [undefined, undefined]]);
  assert.equal(list[0].comments.length, 1, 'the lists of the hosts stay as they are');
});
