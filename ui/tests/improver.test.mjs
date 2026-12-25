// The words of the Improver's introduction: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { examplePost, rate, span } from '../src/improver/example.ts';

const about = { hosts: ['one'], days: 30 };
const tool = (before, now, name = 'edit') => examplePost({ ...about, kind: 'tool', tool: name, before, now });

test('a tool that got better, worse, or fails often', () => {
  const better = tool({ errors: 240, calls: 1200 }, { errors: 8, calls: 400 });
  assert.deepEqual([better.kind, better.title, better.metric.before, better.metric.value], ['result', 'Changing files fails less often now', '1 in 5', '1 in 50']);
  assert.match(better.text, /240 of 1,200 attempts failed\. Since then it is 8 of 400/);
  const worse = tool({ errors: 0, calls: 300 }, { errors: 30, calls: 300 });
  assert.deepEqual([worse.kind, worse.title, worse.metric.before], ['finding', 'Changing files fails more often now', '0 of 300']);
  assert.equal(tool(undefined, { errors: 50, calls: 500 }).title, 'Changing files fails often');
  assert.equal(tool(undefined, { errors: 50, calls: 500 }, 'a_new_tool'), undefined);
});

test('numbers read as people say them', () => {
  assert.equal(rate({ errors: 70, calls: 100 }), '70 of 100');
  assert.equal(span(20_000), '1 minute');
  assert.equal(span(3 * 3_600_000 + 20 * 60_000), '3 hours and 20 minutes');
  assert.equal(span(3_600_000), '1 hour');
});
