// Pictures from other addresses in somebody else's text (an agent's, or imported). Fetching one tells
// that server whatever its address carries, so it waits for a tap: until then a placeholder names the
// host. `holdForeign` puts it into sanitized HTML, the action `foreignImages` answers the tap.

/** CSS in an SVG attribute that fetches something: `url()` of anything but a local id, the other
 *  functions that take an address, or an escape that could spell one of them. */
const FETCHES = /\\|url\(\s*(?!\s*["']?#)|(?:image|set|src|cross-fade)\(/i;
export const fetches = (cssValue: string) => FETCHES.test(cssValue);

type Kind = 'own' | 'foreign' | 'none';

/** `own`: part of the text or from where the app itself comes. `none`: nothing a page could load. */
function resolve(src: string): { kind: Kind; url?: URL } {
  let url: URL;
  try {
    url = new URL(src, document.baseURI);
  } catch {
    return { kind: 'none' };
  }
  // Not `origin`: that is "null" for the desktop app's own scheme.
  const own = url.protocol === 'data:' || url.protocol === 'blob:' || (url.protocol === location.protocol && url.host === location.host);
  return { kind: own ? 'own' : /^https?:$/.test(url.protocol) ? 'foreign' : 'none', url };
}

function span(doc: Document, className: string, text = ''): HTMLElement {
  const el = doc.createElement('span');
  el.className = className;
  el.textContent = text;
  return el;
}

/** Not a `<button>`: inside a `<label>` that would become the labelled control, pressed by a tap on the
 *  label's text. */
function button(doc: Document, act: string, text: string): HTMLElement {
  const el = span(doc, 'btn sm', text);
  el.setAttribute('role', 'button');
  el.tabIndex = 0;
  el.dataset.act = act;
  return el;
}

/** What stands for an `<img>` from another address until it is tapped; undefined for any other image. */
export function heldImage(img: Element): HTMLElement | undefined {
  const { kind, url } = resolve(img.getAttribute('src') ?? '');
  if (kind !== 'foreign' || !url) return;
  const doc = img.ownerDocument;
  const el = span(doc, 'md-image');
  el.dataset.src = url.href;
  for (const side of ['width', 'height']) {
    const value = img.getAttribute(side);
    if (value) el.dataset[side] = value;
  }
  const alt = img.getAttribute('alt')?.trim();
  if (alt) el.append(span(doc, 'md-image-alt', alt));
  const load = button(doc, 'load', 'Load image');
  load.setAttribute('aria-label', `Load image from ${url.host}`);
  const address = button(doc, 'address', 'Address');
  address.setAttribute('aria-expanded', 'false');
  const full = span(doc, 'md-image-url', url.href);
  full.hidden = true;
  const acts = span(doc, 'md-image-acts');
  acts.append(load, address);
  el.append(span(doc, 'md-image-host', url.host), acts, full);
  return el;
}

/** Sound and film from elsewhere become a link: they would load at once, like an image. */
function holdMedia(el: Element) {
  const srcs = [el, ...el.querySelectorAll('source')].flatMap((e) => e.getAttribute('src') ?? []).map(resolve);
  if (srcs.every((s) => s.kind === 'own')) return;
  const url = srcs.find((s) => s.kind === 'foreign')?.url;
  if (!url) return el.remove();
  const a = el.ownerDocument.createElement('a');
  a.href = url.href;
  a.target = '_blank';
  a.rel = 'noopener noreferrer';
  a.textContent = `${el.localName === 'video' ? 'Video' : 'Audio'}: ${url.host}`;
  el.replaceWith(a);
}

/** Takes out of sanitized HTML whatever would fetch from another address by being shown.
 *  `root` must belong to a document without a window: in the page's own the images load already. */
export function holdForeign(root: ParentNode) {
  for (const el of root.querySelectorAll('video, audio')) holdMedia(el);
  for (const img of root.querySelectorAll('img')) {
    const held = heldImage(img);
    if (held) img.replaceWith(held);
    else if (resolve(img.getAttribute('src') ?? '').kind === 'none') img.removeAttribute('src');
  }
  for (const el of root.querySelectorAll('svg, svg *')) {
    for (const { name, value } of [...el.attributes]) {
      const link = /(^|:)href$/i.test(name) && el.localName !== 'a' && !value.trim().startsWith('#');
      if (link || fetches(value)) el.removeAttribute(name);
    }
  }
}

export interface Shown {
  html: string;
  /** Which text this is: while it grows, what was loaded in it stays; another text starts anew. */
  of: string;
}

/** On the element that holds the HTML: loads an image after a tap on its placeholder, that one only. */
export function foreignImages(node: HTMLElement, shown?: Shown) {
  let last = shown;
  /** Loaded by address and how often that address came before in the text: a new rendering gets them back. */
  const loaded = new Map<string, HTMLImageElement>();
  let keys = new Map<Element, string>();

  function restore() {
    keys = new Map();
    const seen = new Map<string, number>();
    for (const el of node.querySelectorAll<HTMLElement>('.md-image[data-src]')) {
      const src = el.dataset.src!;
      const n = seen.get(src) ?? 0;
      seen.set(src, n + 1);
      const key = `${n} ${src}`;
      keys.set(el, key);
      const img = loaded.get(key);
      if (img) el.replaceWith(img);
    }
  }

  function load(el: HTMLElement) {
    const key = keys.get(el);
    const img = document.createElement('img');
    img.referrerPolicy = 'no-referrer';
    img.alt = el.querySelector('.md-image-alt')?.textContent ?? '';
    for (const side of ['width', 'height']) if (el.dataset[side]) img.setAttribute(side, el.dataset[side]!);
    img.onerror = () => {
      if (key) loaded.delete(key);
      failed(el);
      img.replaceWith(el);
    };
    if (key) loaded.set(key, img);
    // The keyboard goes on from the image, not from the top of the page.
    const focused = el.contains(document.activeElement);
    img.src = el.dataset.src!;
    el.replaceWith(img);
    if (focused) {
      img.tabIndex = -1;
      img.focus({ preventScroll: true });
    }
  }

  /** The server is gone, or the app may not load it (the desktop app loads none from elsewhere). */
  function failed(el: HTMLElement) {
    if (el.querySelector('.md-image-failed')) return;
    const note = span(document, 'md-image-failed', 'Could not be loaded here. ');
    const a = document.createElement('a');
    a.href = el.dataset.src!;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.textContent = 'Open in the browser';
    note.append(a);
    el.append(note);
  }

  function act(e: Event) {
    const target = e.target as Element;
    const el = target.closest<HTMLElement>('.md-image[data-src]');
    if (!el) return;
    // Around it may be a link, a label or a row that takes taps.
    e.stopPropagation();
    if (target.closest('.md-image-failed a')) return;
    const which = target.closest<HTMLElement>('[data-act]');
    // Beside the buttons a tap still picks the option it is in, but follows no link.
    if (which || el.closest('a')) e.preventDefault();
    if (which?.dataset.act === 'load') load(el);
    else if (which?.dataset.act === 'address') {
      const full = el.querySelector<HTMLElement>('.md-image-url')!;
      full.hidden = !full.hidden;
      which.setAttribute('aria-expanded', String(!full.hidden));
    }
  }
  function onkeydown(e: KeyboardEvent) {
    if ((e.key === 'Enter' || e.key === ' ') && (e.target as Element).closest('.md-image [data-act]')) act(e);
  }

  node.addEventListener('click', act);
  node.addEventListener('keydown', onkeydown);
  restore();
  return {
    update(next?: Shown) {
      if (next?.of !== last?.of) loaded.clear();
      // The same HTML is not rendered again.
      if (next?.html !== last?.html) restore();
      last = next;
    },
    destroy() {
      node.removeEventListener('click', act);
      node.removeEventListener('keydown', onkeydown);
    },
  };
}
