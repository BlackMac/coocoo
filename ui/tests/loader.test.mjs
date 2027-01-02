// Few at a time, only what is wanted, and never given up: `npm test`.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fetchPicture, Gone, Loader } from '../src/lib/loader.ts';

const flush = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const files = {};
  const asked = [];
  const open = {};
  const loader = new Loader(
    (k) => !!files[k],
    (k, v) => (v === undefined ? delete files[k] : (files[k] = v)),
  );
  const fetch = (k, signal) => {
    asked.push(k);
    return new Promise((ok, fail) => {
      open[k] = { ok: () => ok(`url ${k}`), fail };
      signal.addEventListener('abort', () => fail(new Error('aborted')));
    });
  };
  const want = (k, first) => loader.want(k, (signal) => fetch(k, signal), first);
  return { files, asked, open, loader, want };
}

test('three at a time, and what is scrolled past is never asked for', async (t) => {
  const { files, asked, open, want } = setup(t);
  const release = ['a', 'b', 'c', 'd', 'e', 'f'].map((k) => want(k));
  assert.deepEqual(asked, ['a', 'b', 'c']);
  release[3]();
  release[0]();
  open.a.ok();
  await flush();
  assert.equal(files.a, 'url a', 'under way already: it is kept');
  assert.deepEqual(asked, ['a', 'b', 'c', 'e']);
  want('big', true);
  open.b.ok();
  await flush();
  assert.equal(asked.at(-1), 'big', 'what is opened goes before the list');
  want('a');
  assert.equal(asked.filter((k) => k === 'a').length, 1);
});

test('asked for twice while it loads, it loads once', async (t) => {
  const { asked, open, files, want } = setup(t);
  want('a')();
  want('a');
  assert.deepEqual(asked, ['a']);
  open.a.ok();
  await flush();
  assert.equal(files.a, 'url a');
});

test('what failed is tried again: by itself, when the connection is back, on a tap', async (t) => {
  const { files, asked, open, loader, want } = setup(t);
  want('a');
  const fail = async (err = new Error('lost')) => {
    open.a.fail(err);
    await flush();
  };
  await fail();
  assert.equal(files.a, '');
  t.mock.timers.tick(3000);
  assert.equal(asked.length, 2, 'by itself');
  await fail();
  loader.again();
  assert.equal(asked.length, 3, 'at once');
  await fail();
  loader.again('a');
  assert.equal(asked.length, 4);
  assert.ok(!('a' in files), 'a tap shows that it loads');
  await fail(new Gone('deleted'));
  t.mock.timers.tick(100_000);
  loader.again();
  assert.equal(asked.length, 4, 'what is gone is left alone');
  loader.again('a');
  open.a.ok();
  await flush();
  assert.equal(files.a, 'url a');
});

test('over a new connection what hangs is asked for at once', async (t) => {
  const { files, asked, open, loader, want } = setup(t);
  for (const k of ['a', 'b', 'c', 'd']) want(k);
  loader.restart();
  await flush();
  assert.deepEqual(asked.slice(3), ['a', 'b', 'c'], 'not as a failure, and in the same order');
  assert.deepEqual(files, {});
  open.a.ok();
  await flush();
  assert.equal(files.a, 'url a');
  assert.equal(asked.at(-1), 'd');
});

test('nothing is tried again that nobody looks at', async (t) => {
  const { asked, open, want } = setup(t);
  const release = want('a');
  release();
  open.a.fail(new Error('lost'));
  await flush();
  t.mock.timers.tick(100_000);
  assert.equal(asked.length, 1);
  want('a');
  assert.equal(asked.length, 2, 'back in view');
});

test('a picture comes with the token beside the address, and a hanging one ends', async (t) => {
  const seen = [];
  const server = createServer((req, res) => {
    seen.push([req.url, req.headers.authorization]);
    if (req.url === '/gone') return res.writeHead(404).end();
    if (req.url === '/away') return res.writeHead(503).end();
    res.writeHead(200, { 'content-type': req.url === '/svg' ? 'image/svg+xml' : 'image/png' });
    res.write('abc');
    if (req.url === '/hangs') return;
    // Slow, but something comes all the time.
    setTimeout(() => res.write('d'), 150);
    setTimeout(() => res.end('e'), 300);
  }).listen(0, '127.0.0.1');
  await new Promise((ok) => server.once('listening', ok));
  t.after(() => (server.closeAllConnections(), server.close()));
  const base = `http://127.0.0.1:${server.address().port}`;
  const get = (path) => fetchPicture(base, path, 'secret', new AbortController().signal, 0, 250);
  const url = await get('/png');
  assert.ok(url.startsWith('blob:'));
  assert.equal(await (await fetch(url)).text(), 'abcde');
  assert.deepEqual(seen[0], ['/png', 'Bearer secret']);
  assert.match(await get('/svg'), /^data:image\/svg\+xml;base64,/, 'no address of this site for a drawing');
  await assert.rejects(get('/hangs'));
  await assert.rejects(get('/gone'), Gone);
  await assert.rejects(get('/away'), (err) => !(err instanceof Gone));
});
