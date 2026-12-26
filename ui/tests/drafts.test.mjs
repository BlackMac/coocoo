// The policy stands before everything in an HTML draft: `npm test`. What browsers make of it: drafts.browser.mjs.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { JSDOM } from 'jsdom';
import { draftDocument } from '../src/lib/drafts.ts';

const DRAFTS = {
  'whole page': '<!doctype html><html class="own"><head><title>t</title></head><body><p>x</p></body></html>',
  'no tags': 'x',
  'script first': '<script>1</script><!doctype html><html class="own"><p>x</p>',
  'own policy': '<html class="own"><head><meta http-equiv="Content-Security-Policy" content="default-src *"></head>x',
  broken: '--></script></style></title></head></html>"\'><html class="own"><head><img src="data:,">',
  'comment and byte order mark': '\ufeff<!-- <html> --><html class="own"><body>x',
};
for (const [name, html] of Object.entries(DRAFTS)) {
  test(`The policy comes first: ${name}`, () => {
    const { document } = new JSDOM(draftDocument(html)).window;
    const first = document.head.firstElementChild;
    assert.equal(first.httpEquiv, 'Content-Security-Policy');
    assert.equal(document.querySelector('meta, script, img'), first);
    const directives = Object.fromEntries(first.content.split('; ').map((d) => [d.split(' ')[0], d.split(' ').slice(1)]));
    for (const source of Object.values(directives).flat()) assert.match(source, /^(data:|blob:|'(none|block|unsafe-inline|unsafe-eval)')$/);
    assert.ok(directives['default-src']);
    if (html.includes('class="own"')) assert.equal(document.documentElement.className, 'own');
  });
}
