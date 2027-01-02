// When a host counts as slow, and what is said about it: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LATE_MS, Pulse, slowNotice } from '../src/lib/pulse.ts';

const flush = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

/** A pulse whose host answers a sign of life after `delay(host)` ms, on a mocked clock. */
function pulse(t, delay, error) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const seen = [];
  /** Who is slow now. */
  const told = new Set();
  const p = new Pulse({
    ping: (host) => {
      seen.push('ping');
      return new Promise((ok, fail) => setTimeout(() => (error ? fail(error) : ok({})), delay(host)));
    },
    home: () => 'h',
    why: async () => (seen.push('why'), { load: [9, 9, 9] }),
    slow: (host, stats) => (told.add(host), seen.push(stats ? 'slow, busy' : 'slow')),
    fine: (host) => (told.delete(host), seen.push('fine')),
  });
  const pass = async (ms) => {
    for (let at = 0; at < ms; at += 100) {
      t.mock.timers.tick(100);
      await flush();
    }
  };
  return { p, seen, told, pass };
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

test('a slow way home is not blamed on a linked host', async (t) => {
  // Everything of the linked host comes over home, so it is late by as much.
  const { p, told, pass } = pulse(t, (host) => (host === 'h' ? 4000 : 4100));
  p.watch('linked', never());
  await pass(20_000);
  assert.deepEqual([...told], ['h']);
});

test('a linked host is slow when home is not', async (t) => {
  const { p, told, pass } = pulse(t, (host) => (host === 'h' ? 50 : 4000));
  p.watch('linked', never());
  await pass(4000);
  assert.deepEqual([...told], ['linked']);
});

test('a page that slept calls nobody slow', async (t) => {
  let delay = 1e9;
  const { p, seen, pass } = pulse(t, () => delay);
  p.watch('h', never());
  await pass(LATE_MS + 100);
  // In the pocket: the timers run once it wakes, and then the answer comes.
  t.mock.timers.setTime(Date.now() + 60_000);
  delay = 50;
  await pass(5000);
  assert.ok(!seen.includes('slow'), seen.join());
});

test('the notice names the load and its causes, and only what is known', () => {
  const stats = { cpu: 99, cpuCount: 36, load: [168.2, 90, 40], top: [{ name: 'ffmpeg', count: 2, cpu: 900, key: 'a1' }, { name: 'git', count: 37, cpu: 300 }, { name: 'node', count: 1, cpu: 90, key: 'gone' }] };
  const owner = (k) => (k === 'a1' ? 'Renderer' : undefined);
  assert.equal(slowNotice('ultrabase', 'homebase', stats, owner), 'ultrabase is under heavy load and slow to answer: load 168 on 36 cores, mostly ffmpeg ×2 (Renderer), git ×37, node.');
  assert.equal(slowNotice('ultrabase', 'homebase', { ...stats, top: undefined }, owner), 'ultrabase is under heavy load and slow to answer: load 168 on 36 cores.');
  assert.equal(slowNotice('ultrabase', 'homebase', { ...stats, load: [0, 0, 0], top: [] }, owner), 'ultrabase is under heavy load and slow to answer: CPU 99%.');
  const idle = { ...stats, cpu: 20, load: [3, 3, 3] };
  assert.equal(slowNotice('ultrabase', 'homebase', idle, owner), 'The connection between homebase and ultrabase is slow.');
  // The home daemon itself: no computer is blamed that is not busy.
  assert.equal(slowNotice('homebase', undefined, idle, owner), 'Your connection to Coocoo is slow.');
  assert.equal(slowNotice('homebase', undefined, undefined, owner), 'Coocoo is slow to answer.');
  assert.match(slowNotice('homebase', undefined, stats, owner), /^homebase is under heavy load/);
  assert.equal(slowNotice('ultrabase', 'homebase', undefined, owner), 'ultrabase is slow to answer.');
});
