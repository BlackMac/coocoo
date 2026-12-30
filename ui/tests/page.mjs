// A page of the app with a made-up daemon, for the tests in real browsers.
import { readFileSync } from 'node:fs';
import { after } from 'node:test';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { chromium, webkit } from 'playwright-core';
import { createServer } from 'vite';

export const ENGINES = [
  ['Chrome', () => chromium.launch({ channel: 'chrome', ignoreDefaultArgs: ['--hide-scrollbars'] })],
  ['WebKit', () => webkit.launch({ executablePath: process.env.WEBKIT })],
];

/** The address of the app's own index.html with `page` (a module's source) in place of the app. */
export async function serve(page) {
  const vite = await createServer({
    configFile: false,
    logLevel: 'silent',
    appType: 'custom',
    define: { __APP_VERSION__: '"0"' },
    server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
    plugins: [
      svelte(),
      {
        name: 'test-page',
        resolveId: (id) => (id === '/test/page.js' ? id : undefined),
        load: (id) => (id === '/test/page.js' ? page : undefined),
        configureServer(server) {
          server.middlewares.use(async (req, res, next) => {
            if (new URL(req.url, 'http://x').pathname !== '/') return next();
            res.setHeader('content-type', 'text/html');
            res.end(await server.transformIndexHtml('/', readFileSync('index.html', 'utf8').replace('/src/main.ts', '/test/page.js')));
          });
        },
      },
    ],
  });
  await vite.listen();
  after(() => vite.close());
  return `http://127.0.0.1:${vite.httpServer.address().port}/`;
}
