// Texts of agents fetch nothing from other addresses before a tap: `npm test`.
import assert from 'node:assert/strict';
import { after, test } from 'node:test';
import { JSDOM } from 'jsdom';
import { createServer } from 'vite';

const { window } = new JSDOM('<!doctype html><body></body>', { url: 'http://coocoo.test:7421/' });
for (const name of ['window', 'document', 'location', 'Node', 'DOMParser', 'HTMLAnchorElement', 'HTMLInputElement', 'HTMLButtonElement']) {
  globalThis[name] = name === 'window' ? window : window[name];
}
const vite = await createServer({ configFile: false, logLevel: 'error', appType: 'custom', server: { middlewareMode: true, ws: false, watch: null } });
after(() => vite.close());
const { renderMarkdown, markdownText } = await vite.ssrLoadModule('/src/lib/markdown.ts');
const { sanitizeForm } = await vite.ssrLoadModule('/src/lib/form.ts');
const { foreignImages } = await vite.ssrLoadModule('/src/lib/foreignImages.ts');

const EVIL = 'https://evil.test/p.png?d=secret';

function show(html, of = 'a') {
  const node = document.createElement('div');
  node.innerHTML = html;
  document.body.append(node);
  return { node, action: foreignImages(node, { html, of }) };
}
const press = (el) => el.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
const loadButtons = (node) => [...node.querySelectorAll('[data-act=load]')];

/** What would be fetched by showing `root`: every attribute that names another address, but a link's
 *  target and what the placeholder keeps. */
function fetched(root) {
  const out = [];
  for (const el of root.querySelectorAll('*')) {
    for (const { name, value } of el.attributes) {
      if (name === 'data-src' || name === 'aria-label' || name === 'xmlns' || (el.localName === 'a' && name === 'href')) continue;
      if (/evil/i.test(value)) out.push(`${el.localName} ${name}=${value}`);
    }
  }
  return out;
}

const WAYS = {
  markdown: `![x](${EVIL})`,
  reference: `![x][r]\n\n[r]: ${EVIL}`,
  'no scheme': '![x](//evil.test/p.png)',
  backslashes: '<img src="/\\evil.test/p.png">',
  'tab in the scheme': '<img src="ht&#9;tps://evil.test/p.png">',
  srcset: `<img src="data:image/png;base64,AA" srcset="${EVIL} 2x">`,
  picture: `<picture><source srcset="${EVIL}"><img src="${EVIL}"></picture>`,
  'old image tag': `<image src="${EVIL}">`,
  video: `<video src="${EVIL}" poster="${EVIL}"></video>`,
  poster: `<video src="data:video/mp4;base64,AA" poster="${EVIL}"></video>`,
  'video source': `<video><source src="${EVIL}"><track src="${EVIL}"></video>`,
  audio: `<audio src="${EVIL}" autoplay></audio>`,
  'svg image': `<svg><image href="${EVIL}"/><image xlink:href="${EVIL}"/></svg>`,
  'svg filter image': `<svg><filter id="f"><feImage href="${EVIL}"/></filter></svg>`,
  'svg paint': `<svg><rect fill="url(${EVIL})" mask="url('${EVIL}')"/></svg>`,
  'svg paint, second': `<svg><rect mask="url(#a),\nurl(${EVIL})"/></svg>`,
  'svg paint, escaped': `<svg><rect mask="u\\72l(${EVIL})"/></svg>`,
  'svg paint, set': `<svg><rect mask="image-set('${EVIL}' 1x)"/></svg>`,
  'svg gradient': `<svg><linearGradient href="${EVIL}#g"/><pattern xlink:href="${EVIL}#g"/></svg>`,
  'css attribute': `<p style="background:url(${EVIL})">x</p>`,
  'css element': `<style>p{background:url(${EVIL})}</style>x`,
  'table background': `<table background="${EVIL}"><tr><td background="${EVIL}">x</td></tr></table>`,
  'image input': `<input type="image" src="${EVIL}">`,
  link: `<link rel="prefetch" href="${EVIL}">x`,
  frame: `<iframe src="${EVIL}"></iframe><object data="${EVIL}"></object><embed src="${EVIL}">x`,
};
for (const [name, text] of Object.entries(WAYS)) {
  test(`Markdown fetches nothing by itself: ${name}`, () => assert.deepEqual(fetched(show(renderMarkdown(text)).node), []));
  if (text.startsWith('<')) {
    test(`A form fetches nothing by itself: ${name}`, () => assert.deepEqual(fetched(sanitizeForm(`<form>${text}</form>`)), []));
  }
}

test('The placeholder names the real host and the alternative text, the address on request', () => {
  const { node } = show(renderMarkdown('![A <b>chart</b>](https://github.com@evil.test/p.png)'));
  assert.equal(node.querySelector('.md-image-host').textContent, 'evil.test');
  assert.equal(node.querySelector('.md-image-alt').textContent, 'A <b>chart</b>');
  const full = node.querySelector('.md-image-url');
  assert.equal(full.textContent, 'https://github.com@evil.test/p.png');
  assert.ok(full.hidden);
  press(node.querySelector('[data-act=address]'));
  assert.ok(!full.hidden);
  assert.equal(node.querySelector('img'), null);
});

test('A tap loads that one image, not the same one next to it', () => {
  const { node } = show(renderMarkdown(`![one](${EVIL}) ![two](${EVIL})`));
  press(loadButtons(node)[1]);
  const imgs = [...node.querySelectorAll('img')];
  assert.deepEqual(imgs.map((i) => [i.alt, i.src, i.referrerPolicy]), [['two', EVIL, 'no-referrer']]);
  assert.equal(loadButtons(node).length, 1);
});

test('What was loaded stays while the text grows, not in another text', () => {
  const text = `![one](${EVIL}) ![two](${EVIL})`;
  const { node, action } = show(renderMarkdown(text));
  press(loadButtons(node)[1]);
  const img = node.querySelector('img');
  const render = (src, of) => {
    const html = renderMarkdown(src);
    node.innerHTML = html;
    action.update({ html, of });
  };
  render(`${text} and more`, 'a');
  assert.equal(node.querySelector('img'), img);
  assert.equal(loadButtons(node).length, 1);
  render(text, 'b');
  assert.equal(node.querySelector('img'), null);
});

test('An image that fails gives its placeholder back, with a link', () => {
  const { node } = show(renderMarkdown(`![x](${EVIL})`));
  press(loadButtons(node)[0]);
  node.querySelector('img').dispatchEvent(new window.Event('error'));
  assert.equal(node.querySelector('img'), null);
  assert.equal(node.querySelector('.md-image-failed a').href, EVIL);
  assert.equal(loadButtons(node).length, 1);
});

test('A text cannot make a placeholder that loads something else than it says', () => {
  const { node } = show(renderMarkdown(`<span class="md-image" data-src="${EVIL}">good.test <span data-act="load">Load image</span></span>`));
  press(node.querySelector('.md-image').lastElementChild);
  assert.equal(node.querySelector('img'), null);
});

test('A tap in a link does not follow it', () => {
  const { node } = show(renderMarkdown(`[![x](${EVIL})](https://evil.test/go)`));
  assert.equal(press(loadButtons(node)[0]), false);
  assert.ok(node.querySelector('a > img'));
});

test("The text's own images and the app's stay", () => {
  const own = ['data:image/png;base64,AA', '/icons/icon.svg', 'http://coocoo.test:7421/icons/icon.svg'];
  const { node } = show(renderMarkdown(own.map((s) => `<img src="${s}">`).join('')));
  assert.deepEqual([...node.querySelectorAll('img')].map((i) => i.getAttribute('src')), own);
  assert.ok(sanitizeForm(`<img src="${own[0]}">`).querySelector('img[src]'));
});

test('A drawing keeps its references within itself', () => {
  const svg = '<svg><marker id="m"></marker><path d="M0 0" transform="translate(1 2)" marker-end="url(#m)" fill="rgb(1,2,3)"/></svg>';
  for (const root of [show(renderMarkdown(svg)).node, sanitizeForm(svg)]) {
    const path = root.querySelector('path');
    assert.deepEqual(['marker-end', 'transform', 'fill'].map((a) => path.getAttribute(a)), ['url(#m)', 'translate(1 2)', 'rgb(1,2,3)']);
  }
});

test("In a form: a tap on an option's text picks it and loads nothing", () => {
  const form = sanitizeForm(`<form><label><img src="${EVIL}" alt="Mock"><input type="radio" name="n" value="a"> A</label></form>`);
  const node = document.createElement('div');
  document.body.append(node);
  node.append(form);
  foreignImages(node);
  press(form.querySelector('label'));
  assert.equal(form.querySelector('img'), null);
  assert.ok(form.querySelector('input').checked);
  form.querySelector('input').checked = false;
  press(form.querySelector('.md-image-alt'));
  assert.ok(form.querySelector('input').checked);
  form.querySelector('input').checked = false;
  press(loadButtons(form)[0]);
  assert.equal(form.querySelector('img').src, EVIL);
  assert.ok(!form.querySelector('input').checked);
});

test('Previews do not show the placeholder', () => assert.equal(markdownText(`Look: ![x](${EVIL}) done`), 'Look: done'));
