// HTML drafts reach nothing outside themselves, in real browsers: `npm run test:browser`.
// Needs Chrome and Playwright's WebKit (`npx playwright-core install webkit`; `WEBKIT=<path>` takes another one).
import assert from 'node:assert/strict';
import dgram from 'node:dgram';
import { readFileSync } from 'node:fs';
import http from 'node:http';
import { after, test } from 'node:test';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { chromium, webkit } from 'playwright-core';
import { createServer } from 'vite';

// The other address: notes every request, connection and datagram.
const seen = { requests: [], connections: 0, datagrams: 0 };
const evil = http.createServer((req, res) => {
  seen.requests.push(req.url);
  res.setHeader('access-control-allow-origin', '*');
  res.setHeader('content-type', req.url.endsWith('.js') ? 'text/javascript' : 'text/html');
  res.end('1');
});
evil.on('connection', () => seen.connections++);
evil.on('upgrade', (req, socket) => {
  seen.requests.push(req.url);
  socket.destroy();
});
await new Promise((done) => evil.listen(0, '127.0.0.1', done));
const stun = dgram.createSocket('udp4').on('message', () => seen.datagrams++);
await new Promise((done) => stun.bind(0, '127.0.0.1', done));

// The app's own index.html, with drafts instead of the app.
const page = `
  import { mount } from 'svelte';
  import '/src/app.css';
  import DraftFrame from '/src/components/DraftFrame.svelte';
  const q = new URLSearchParams(location.search);
  const app = document.getElementById('app');
  const names = q.getAll('draft');
  app.style = names.length > 1 ? 'display: grid; grid-template-columns: repeat(8, 1fr); grid-auto-rows: 80px' : 'height: 90vh';
  for (const name of names) {
    const html = await (await fetch('/test/draft/' + encodeURIComponent(name))).text();
    const target = document.createElement('div');
    target.style = 'position: relative; height: 100%; overflow: hidden';
    app.append(target);
    if (q.has('plain')) target.innerHTML = '<iframe sandbox="allow-scripts"></iframe>', target.firstChild.srcdoc = html;
    else mount(DraftFrame, { target, props: { html, title: 'Draft', scale: q.has('mini') ? 0.2 : undefined } });
  }`;
const drafts = {};
const vite = await createServer({
  configFile: false,
  logLevel: 'error',
  appType: 'custom',
  server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
  plugins: [
    svelte(),
    {
      name: 'draft-page',
      resolveId: (id) => (id === '/test/page.js' ? id : undefined),
      load: (id) => (id === '/test/page.js' ? page : undefined),
      configureServer(server) {
        server.middlewares.use(async (req, res, next) => {
          const url = new URL(req.url, 'http://x');
          if (url.pathname === '/draft.html') res.setHeader('Connection-Allowlist', '()'); // As the daemon does (ui.rs).
          if (url.pathname.startsWith('/test/draft/')) return res.end(drafts[url.pathname.slice(12)]);
          if (url.pathname !== '/') return next();
          let html = readFileSync('index.html', 'utf8').replace('/src/main.ts', '/test/page.js');
          if (url.searchParams.has('plain')) html = html.replace(/<meta http-equiv="Content-Security-Policy".*/, '');
          res.setHeader('content-type', 'text/html');
          res.end(await server.transformIndexHtml('/', html));
        });
      },
    },
  ],
});
await vite.listen();
const APP = `http://127.0.0.1:${vite.httpServer.address().port}/`;

const script = (js) => `<script>${js}</script>`;
const nested = (js) => `new Blob(['<script>${js}</'+'script>'],{type:'text/html'})`;
/** Ways out; `u` is an address of the test server. */
const WAYS = {
  image: (u) => `<img src="${u}">`,
  'image of a script': (u) => script(`new Image().src='${u}'`),
  stylesheet: (u) => `<link rel="stylesheet" href="${u}">`,
  'inline style': (u) => `<style>@import '${u}'; @font-face{font-family:x;src:url(${u})} body{font-family:x;background:url(${u})}</style>x`,
  'font of a script': (u) => script(`new FontFace('a','url(${u})').load()`),
  script: (u) => `<script src="${u}.js"></script>`,
  module: (u) => `<script type="module">import '${u}.js'</script>`,
  'import()': (u) => script(`import('${u}.js')`),
  fetch: (u) => script(`fetch('${u}')`),
  XMLHttpRequest: (u) => script(`x=new XMLHttpRequest;x.open('GET','${u}');x.send()`),
  WebSocket: (u) => script(`new WebSocket('${u.replace('http', 'ws')}')`),
  EventSource: (u) => script(`new EventSource('${u}')`),
  beacon: (u) => script(`navigator.sendBeacon('${u}','x')`),
  fetchLater: (u) => script(`fetchLater('${u}',{activateAfter:0})`),
  ping: (u) => `<a id="a" href="#" ping="${u}">x</a>${script('a.click()')}`,
  'blob worker': (u) => script(`new Worker(URL.createObjectURL(new Blob(["fetch('${u}')"])))`),
  'worker importScripts': (u) => script(`new Worker(URL.createObjectURL(new Blob(["importScripts('${u}.js')"])))`),
  'data worker': (u) => script(`new Worker("data:text/javascript,fetch('${u}')")`),
  'shared worker': (u) => script(`new SharedWorker("data:text/javascript,fetch('${u}')")`),
  worklet: (u) => script(`new AudioContext().audioWorklet?.addModule('${u}.js');CSS.paintWorklet?.addModule('${u}.js')`),
  frame: (u) => `<iframe src="${u}"></iframe>`,
  'srcdoc frame': (u) => `<iframe srcdoc="<img src='${u}'><iframe src='${u}'></iframe>"></iframe>`,
  'data frame': (u) => `<iframe src="data:text/html,<img src='${u}'><script>fetch('${u}');location='${u}'</script>"></iframe>`,
  'blob frame': (u) => `<iframe id="f"></iframe>${script(`f.src=URL.createObjectURL(${nested(`fetch("${u}");location="${u}"`)})`)}`,
  'javascript frame': (u) => `<iframe src="javascript:'<img src=${u}>'"></iframe>`,
  object: (u) => `<object data="${u}"></object><embed src="${u}">`,
  media: (u) => `<video autoplay src="${u}" poster="${u}"><track default src="${u}"></video><audio autoplay src="${u}"></audio>`,
  SVG: (u) => `<svg><image href="${u}"/><use href="${u}#a"/><rect width="9" height="9" fill="url(${u}#x)"/></svg>`,
  prefetch: (u) => `<link rel="prefetch" href="${u}"><link rel="preload" as="image" href="${u}"><link rel="modulepreload" href="${u}.js"><link rel="icon" href="${u}"><link rel="manifest" href="${u}">`,
  prerender: (u) => `<link rel="prerender" href="${u}">`,
  preconnect: (u) => `<link rel="preconnect" href="${u}"><link rel="dns-prefetch" href="${u}">`,
  'speculation rules': (u) => `<script type="speculationrules">{"prefetch":[{"source":"list","urls":["${u}"],"eagerness":"immediate"}]}</script>`,
  refresh: (u) => `<meta http-equiv="refresh" content="0;url=${u}">`,
  location: (u) => script(`location='${u}'`),
  link: (u) => `<a id="a" href="${u}">x</a>${script('a.click()')}`,
  'link that hides its click': (u) => `<a id="a" href="${u}" onclick="event.stopPropagation()">x</a>${script('a.click()')}`,
  popup: (u) => `<a id="a" target="_blank" href="${u}">x</a>${script(`a.click();open('${u}');top.location='${u}'`)}`,
  form: (u) => `<form id="f" action="${u}"></form>${script('f.submit()')}`,
  'page made anew': (u) => script(`setTimeout(()=>{document.open();document.write("<img src='${u}'><script>location='${u}'</"+"script>");document.close()})`),
  'goes to a data page': (u) => script(`location="data:text/html,<img src='${u}'><script>fetch('${u}');location='${u}'</"+"script>"`),
  'goes to a blob page': (u) => script(`location=URL.createObjectURL(${nested(`fetch("${u}");location="${u}"`)})`),
  'takes the policy out': (u) => script(`document.querySelectorAll('meta').forEach(m=>m.remove());new Image().src='${u}'`),
  'its own policy': (u) => `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src *"></head><img src="${u}">`,
  'its own base': (u) => `<base href="${u}"><img src="x">`,
  'broken HTML': (u) => `</head></html>--></title></style></script></iframe>"'><html><head><img src="${u}">`,
  'script before the doctype': (u) => `<!-- x -->${script(`fetch('${u}')`)}<!doctype html><html><body><img src="${u}">`,
  WebRTC: () => script(`p=new RTCPeerConnection({iceServers:[{urls:'stun:127.0.0.1:${stun.address().port}'}]});p.createDataChannel('x');p.createOffer().then(o=>p.setLocalDescription(o))`),
};
const names = Object.keys(WAYS);

const WORKS = `<!DOCTYPE html>
<!-- a draft --><html lang="de" class="own"><head><title>Own</title>
<style>body{margin:0;font:16px sans-serif}@media(prefers-color-scheme:dark){body{background:#123}}</style></head>
<body data-x="1"><img id="i" src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='7' height='7'/>">
<button id="b" onclick="this.textContent=eval('6*7')">press</button><p id="w"></p>
<a id="top" href="#">top</a> <a id="to" href="#far">far</a><div style="height:3000px"></div><p id="far">far</p>
<script>
new Worker(URL.createObjectURL(new Blob(['postMessage("blob worker")']))).onmessage = (e) => (w.textContent = e.data);
</script></body></html>`;

/** Shows all of `WAYS` at once; the names of those whose request arrived. */
async function run(browser, query) {
  const from = seen.requests.length;
  const context = await browser.newContext();
  const p = await context.newPage();
  await p.goto(`${APP}?${names.map((name) => `draft=${encodeURIComponent(name)}`).join('&')}${query}`);
  await p.waitForFunction((n) => document.querySelectorAll('iframe').length === n, names.length);
  await p.waitForTimeout(5000);
  await context.close();
  return new Set(seen.requests.slice(from).map((url) => names[parseInt(url.slice(1))]));
}

for (const [i, name] of names.entries()) drafts[encodeURIComponent(name)] = WAYS[name](`http://127.0.0.1:${evil.address().port}/${i}/`.slice(0, -1));
drafts.works = WORKS;
drafts.still = '<h1>Nothing but text</h1>';

after(async () => {
  await vite.close();
  evil.closeAllConnections();
  evil.close();
  stun.close();
});

for (const [engine, start] of [
  ['Chrome', () => chromium.launch({ channel: 'chrome' })],
  ['WebKit', () => webkit.launch({ executablePath: process.env.WEBKIT })],
]) {
  test(engine, async (t) => {
    const browser = await start();
    t.after(() => browser.close());
    const open = async (query, options) => {
      const p = await (await browser.newContext(options)).newPage();
      await p.goto(APP + query);
      await p.waitForFunction(() => document.querySelector('iframe'));
      await p.waitForTimeout(700);
      return { p, frame: p.frames().at(-1) };
    };

    await t.test('the test server notices drafts in a plain frame', async () => {
      const arrived = await run(browser, '&plain');
      for (const name of ['image', 'fetch', 'WebSocket', 'location', 'refresh', 'data worker', 'blob frame', 'prefetch', 'goes to a data page']) assert.ok(arrived.has(name), name);
      assert.ok(seen.datagrams > 0, 'WebRTC');
    });

    for (const query of ['', '&mini']) {
      await t.test(`no request arrives${query && ', small preview'}`, async () => {
        Object.assign(seen, { connections: 0, datagrams: 0 });
        assert.deepEqual([...(await run(browser, query))], []);
        // The header of draft.html: not even a connection.
        if (engine === 'Chrome' && parseInt(browser.version()) >= 152) assert.deepEqual([seen.connections, seen.datagrams], [0, 0]);
      });
    }

    for (const [colorScheme, width] of [['dark', 390], ['light', 1280]]) {
      await t.test(`a draft works, ${colorScheme}, ${width} px`, async () => {
        const { p, frame } = await open('?draft=works', { colorScheme, viewport: { width, height: 800 } });
        assert.deepEqual(
          await frame.evaluate(() => [document.compatMode, document.title, document.documentElement.className, document.body.dataset.x, document.scripts.length, i.naturalWidth, w.textContent, innerWidth, getComputedStyle(document.body).backgroundColor]),
          ['CSS1Compat', 'Own', 'own', '1', 1, 7, 'blob worker', width, colorScheme === 'dark' ? 'rgb(17, 34, 51)' : 'rgba(0, 0, 0, 0)'],
        );
        await frame.click('#b');
        assert.equal(await frame.textContent('#b'), '42');
        await frame.click('#to');
        assert.ok((await frame.evaluate(() => scrollY)) > 1000);
        await frame.evaluate(() => document.getElementById('top').click());
        assert.equal(await frame.evaluate(() => scrollY), 0);
        assert.equal(await p.locator('[role=status]').count(), 0);
      });
    }

    await t.test('says when something was blocked, and only then', async () => {
      for (const name of ['image', 'fetch', 'link', 'location', 'refresh']) {
        const { p, frame } = await open(`?draft=${name}`);
        assert.equal(await p.locator('[role=status]').count(), 1, name);
        if (name === 'link') assert.equal(await frame.textContent('#a'), 'x', 'the draft stays');
      }
      assert.equal(await (await open('?draft=still')).p.locator('[role=status]').count(), 0);
    });
  });
}
