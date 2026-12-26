// The order of “Needs you”: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { arrange, dayOf, laterLine, tomorrow } from '../src/lib/needs.ts';

const NOW = new Date(2027, 0, 5, 14, 0).getTime();
const HOUR = 3_600_000;
const day = (n) => dayOf(NOW + n * 24 * HOUR);
const entry = (key, hours, need = {}, more = {}) => ({ key, kind: 'decision', host: 'h', ts: NOW - hours * HOUR, need: { id: key, ...need }, ...more });
const question = (key, hours, more = {}) => ({ key, kind: 'question', host: 'h', ts: NOW - hours * HOUR, request: {}, ...more });
const keys = (list) => list.map((i) => i.key);

test('urgent, due, waiting agents, the rest; the oldest first, three at once', () => {
  const a = arrange(
    [entry('new', 1), entry('old', 50), question('asks', 2), entry('due', 1, { due: day(0) }), entry('overdue', 3, { due: day(-2) }), entry('fire', 0, { urgent: 'why' }), entry('jan', 9, { due: day(3) }), entry('soon', 1, { due: day(1) })],
    NOW,
  );
  assert.deepEqual(keys(a.urgent), ['fire']);
  assert.deepEqual(keys(a.now), ['overdue', 'due', 'asks']);
  assert.deepEqual(keys(a.dated), ['soon', 'jan']);
  assert.deepEqual(keys(a.later), ['old', 'new']);
});

test('what was put off is back by itself, urgent things cannot be put off', () => {
  const until = tomorrow(NOW);
  const items = [question('q', 5, { until }), entry('u', 1, { urgent: 'why' }, { until }), entry('e', 1)];
  assert.deepEqual(keys(arrange(items, NOW).later), ['q']);
  assert.deepEqual(keys(arrange(items, NOW).urgent), ['u']);
  assert.deepEqual(keys(arrange(items, until).now), ['q', 'e']);
  assert.equal(new Date(until).getHours(), 8);
  assert.equal(laterLine(arrange(items, NOW).later, NOW, () => '5h').detail, '1 agent is waiting, 1 back tomorrow');
});

test('one pull request is one entry over all hosts', () => {
  const pr = 'https://github.com/o/r/pull/1';
  const a = arrange([entry('b', 1, { pr }, { host: 'two' }), entry('a', 4, { pr }), entry('c', 9)], NOW);
  assert.deepEqual(keys(a.now), ['c', 'a']);
});
