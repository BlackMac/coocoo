// One message per limit for all linked hosts: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { QuotaNews } from '../src/lib/quotaNews.ts';

const event = (until, agents, over = false, more = {}) => ({ provider: 'p', until, agents, over, ...more });

test('hosts with the same limit say so once', () => {
  const news = new QuotaNews();
  const say = (host, e) => {
    const said = news.heard(host, e);
    return said && [said.event.agents.join(' '), said.loud];
  };
  assert.deepEqual(say('a', event(9e6, ['one'])), ['one', true]);
  assert.deepEqual(say('b', event(9e6 + 1000, ['two'])), ['one two', false]);
  assert.equal(say('b', event(9e6 + 1000, ['two'])), undefined);
  assert.equal(say('a', event(9e6, ['one'], true)), undefined, '`b` still waits');
  assert.deepEqual(say('b', event(9e6, ['two'], true)), ['two', false]);
  assert.deepEqual(say('a', event(12e6, ['one'])), ['one', true], 'not over after all');
  assert.deepEqual(say('a', event(20e6, ['one'])), ['one', true]);
});

test('little left is said once for all hosts', () => {
  const news = new QuotaNews();
  const low = (host, until, pool) => !!news.heard(host, event(until, [], false, { low: true, pool }));
  assert.deepEqual([low('a', 9e6), low('b', 9e6 + 1), low('b', 9e6, 'x'), low('a', 99e6)], [true, false, true, true]);
});
