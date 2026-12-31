// The order of “Needs you”: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { arrange, backLabel, conflictLine, dayOf, dueLabel, laterLine, laterUntil, tomorrow } from '../src/lib/needs.ts';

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
  assert.equal(laterLine(arrange(items, NOW).later, NOW, () => '5h').detail, '1 agent is waiting, 1 back by tomorrow');
});

test('one pull request is one entry over all hosts', () => {
  const pr = 'https://github.com/o/r/pull/1';
  const a = arrange([entry('b', 1, { pr }, { host: 'two' }), entry('a', 4, { pr }), entry('c', 9)], NOW);
  assert.deepEqual(keys(a.now), ['c', 'a']);
});

test('a pull request with conflicts says so and keeps its place', () => {
  const pr = 'https://github.com/o/r/pull/1';
  const conflict = { at: NOW, to: { id: 'a', title: 'Search' } };
  assert.equal(conflictLine({ pr, conflict }), 'Has conflicts, Search is told');
  assert.equal(conflictLine({ pr, conflict: { at: NOW } }), 'Has conflicts');
  assert.equal(conflictLine({ pr }), undefined, 'resolved, or a host that does not know');
  assert.equal(conflictLine({ pr, conflict, closed: { at: NOW, why: 'done' } }), undefined);
  const list = (more) => keys(arrange([entry('old', 9), entry('pr', 5, { pr, ...more }), entry('new', 1)], NOW).now);
  assert.deepEqual(list({ conflict }), list({}));
});

test('later never goes beyond what is due, and says when it is back', () => {
  const at = (d, h, m = 0) => new Date(2027, 0, d, h, m).getTime();
  const back = (need, now = NOW) => {
    const until = laterUntil(need, now);
    return until && backLabel(until, now);
  };
  assert.equal(back(undefined), 'tomorrow 8:00');
  assert.equal(back({ due: day(9) }), 'tomorrow 8:00');
  assert.equal(back({ due: day(1) }), 'tomorrow 8:00');
  assert.equal(back({ due: day(0) }), 'today 18:00');
  assert.equal(back({ due: day(0) }, at(5, 19)), undefined);
  assert.equal(back({ due: day(-1) }), 'tomorrow 8:00');
  const timed = { due: day(0), dueAt: at(5, 18), remindAt: at(5, 17, 45) };
  assert.equal(back(timed), 'today 17:45');
  assert.equal(back(timed, at(5, 17, 50)), undefined);
  assert.equal(back(timed, at(5, 18, 1)), 'tomorrow 8:00');
  assert.equal(back({ due: day(1), dueAt: at(6, 7), remindAt: at(6, 6, 45) }), 'tomorrow 6:45');
  assert.equal(dueLabel(timed, NOW), 'today 18:00');
});

test('a time of day counts where the user is, whatever day it is on the host', () => {
  const a = arrange([entry('late', 1, { due: day(0), dueAt: new Date(2027, 0, 5, 20).getTime() }), entry('soon', 1, { due: day(1), dueAt: new Date(2027, 0, 5, 16).getTime() }), entry('any', 9, { due: day(0) })], NOW);
  assert.deepEqual(keys(a.now), ['soon', 'late', 'any']);
});
