// When a host counts as slow, and what is said about it: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LATE_MS, Pulse, slowNotice } from '../src/lib/pulse.ts';

const flush = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

/** A pulse whose host answers a sign of life after `delay()` ms, on a mocked clock. */
function pulse(t, delay, error) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const seen = [];
  const p = new Pulse({
    ping: () => {
      seen.push('ping');
      return new Promise((ok, fail) => setTimeout(() => (error ? fail(error) : ok({})), delay()));
    },
    why: async () => (seen.push('why'), { load: [9, 9, 9] }),
    slow: (_, stats) => seen.push(stats ? 'slow, busy' : 'slow'),
    fine: () => seen.push('fine'),
  });
  const pass = async (ms) => {
    for (let at = 0; at < ms; at += 100) {
      t.mock.timers.tick(100);
      await flush();
    }
  };
  return { p, seen, pass };
}
const never = () => new Promise(() => {});

test('a request answered in time asks for nothing', async (t) => {
  const { p, seen, pass } = pulse(t, () => 5);
  p.watch('h', Promise.resolve());
  p.watch('h', Promise.reject(new Error('refused')).catch(() => {}));
  await pass(5000);
  assert.deepEqual(seen, []);
});

test('a long request to a host that answers is no slow host', async (t) => {
  const { p, seen, pass } = pulse(t, () => 20);
  p.watch('h', never());
  await pass(LATE_MS + 5000);
  assert.deepEqual(seen, ['ping']);
});

test('a slow host is told once with its reason, until it answers quickly again', async (t) => {
  let delay = 4000;
  const { p, seen, pass } = pulse(t, () => delay);
  p.watch('h', never());
  p.watch('h', never());
  await pass(LATE_MS + LATE_MS);
  assert.deepEqual(seen, ['ping', 'slow']);
  await pass(4000);
  assert.deepEqual(seen, ['ping', 'slow', 'why', 'slow, busy']);
  delay = 10;
  await pass(10_000);
  assert.equal(seen.at(-1), 'fine');
  const before = seen.length;
  await pass(20_000);
  assert.equal(seen.length, before, 'nobody asks a host that is fine');
  p.watch('h', never());
  await pass(LATE_MS + 200);
  assert.equal(seen.at(-1), 'ping', 'it is watched again');
});

test('an older daemon that does not know the question has answered; a lost host is not slow', async (t) => {
  for (const code of ['unknown_method', 'unavailable']) {
    const { p, seen, pass } = pulse(t, () => 20, Object.assign(new Error(code), { code }));
    p.watch('h', never());
    await pass(LATE_MS + 5000);
    assert.deepEqual(seen, ['ping'], code);
    t.mock.timers.reset();
  }
});

test('the notice names the load and its causes, and only what is known', () => {
  const stats = { cpu: 99, cpuCount: 36, load: [168.2, 90, 40], top: [{ name: 'ffmpeg', count: 2, cpu: 900, key: 'a1' }, { name: 'git', count: 37, cpu: 300 }, { name: 'node', count: 1, cpu: 90, key: 'gone' }] };
  const owner = (k) => (k === 'a1' ? 'Renderer' : undefined);
  assert.equal(slowNotice('ultrabase', stats, owner), 'ultrabase is under heavy load and slow to answer: load 168 on 36 cores, mostly ffmpeg ×2 (Renderer), git ×37, node.');
  assert.equal(slowNotice('ultrabase', { ...stats, top: undefined }, owner), 'ultrabase is under heavy load and slow to answer: load 168 on 36 cores.');
  assert.equal(slowNotice('ultrabase', { ...stats, load: [0, 0, 0], top: [] }, owner), 'ultrabase is under heavy load and slow to answer: CPU 99%.');
  assert.equal(slowNotice('ultrabase', { ...stats, cpu: 20, load: [3, 3, 3] }, owner), 'ultrabase is slow to answer.');
  assert.equal(slowNotice('ultrabase', undefined, owner), 'ultrabase is slow to answer.');
});
