// What folds in a chat: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { firstLine, folds, span } from '../src/lib/quiet.ts';

/** `u` user, `r` report, `t` tool, `a` answer, `q` quiet answer to the last report, `e` error, `n` notice. */
function chat(kinds) {
  let from = 0;
  return [...kinds].map((k, i) => {
    const seq = i + 1;
    if (k === 'r') from = seq;
    const kind = { u: 'user', r: 'user', t: 'tool', e: 'error', n: 'notice' }[k] ?? 'assistant';
    return { seq, id: String(seq), ts: seq * 1000, kind, ...(k === 'q' ? { quiet: { from, since: from * 1000, reports: 2 } } : {}) };
  });
}
const ranges = (kinds, open) => folds(chat(kinds), open).map((f) => [f.start, f.end, f.reports]);

test('stretches next to each other are one fold', () => {
  assert.deepEqual(ranges('uarttqrqrarq'), [[2, 7, 4], [10, 11, 2]]);
  assert.deepEqual(ranges('ua'), []);
  assert.deepEqual(ranges('rqurqnrq'), [[0, 1, 2], [3, 4, 2], [6, 7, 2]]);
});

test('an error, a message of the user and what somebody reads stay open', () => {
  assert.deepEqual(ranges('retq'), []);
  assert.deepEqual(ranges('rutq'), []);
  assert.deepEqual(ranges('rqrqrq', { 4: true }), [[0, 1, 2], [4, 5, 2]]);
});

test('a stretch whose beginning is on an earlier page folds as far as it is there', () => {
  const f = folds(chat('urttqrq').slice(3));
  assert.deepEqual(f.map((f) => [f.start, f.end, f.reports, f.since]), [[0, 3, 4, 2000]]);
});

test('the line shows the latest state as plain text', () => {
  assert.equal(firstLine('\n---\n## **Tax rules** merged, see [the `diff`](https://x.test/a)\nMore'), 'Tax rules merged, see the diff');
  assert.equal(firstLine('- *Done*: snake_case_name stays'), 'Done: snake_case_name stays');
  assert.equal(firstLine(' \n***\n'), '');
});

test('the span names a day only where it is needed', () => {
  const at = (d, h, m) => new Date(2027, 0, d, h, m).getTime();
  const parts = (s) => s.split(' – ').length;
  assert.equal(parts(span(at(5, 11, 32), at(5, 13, 41), at(5, 14, 0))), 2);
  assert.equal(parts(span(at(5, 11, 32), at(5, 11, 32), at(5, 14, 0))), 1);
  const today = span(at(5, 11, 32), at(5, 13, 41), at(5, 14, 0));
  assert.ok(span(at(5, 11, 32), at(5, 13, 41), at(6, 14, 0)).length > today.length);
  assert.ok(span(at(4, 23, 50), at(5, 0, 10), at(5, 14, 0)).length > today.length);
});
