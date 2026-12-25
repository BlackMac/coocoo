// Markdown → sanitized HTML for assistant messages (marked + DOMPurify).

import DOMPurify from 'dompurify';
import { Marked, type Tokens } from 'marked';

const escape = (s: string) =>
  s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);

const md = new Marked({
  gfm: true,
  breaks: false,
  renderer: {
    code({ text, lang }: Tokens.Code) {
      const language = (lang ?? '').split(/\s/)[0];
      return `<div class="md-code"><div class="md-code-head"><span>${escape(language || 'text')}</span><button type="button" class="md-copy" data-copy>Copy</button></div><pre><code>${escape(text)}</code></pre></div>`;
    },
  },
});

DOMPurify.addHook('afterSanitizeAttributes', (node) => {
  if (node instanceof HTMLAnchorElement) {
    node.setAttribute('target', '_blank');
    node.setAttribute('rel', 'noopener noreferrer');
  }
  // The text is somebody else's: it must not borrow the look of the app around it.
  for (const c of [...node.classList]) if (!c.startsWith('md-')) node.classList.remove(c);
  // Of the controls only a task list's box is Markdown, and the copy button above.
  if (node instanceof HTMLInputElement && node.type !== 'checkbox') node.remove();
  if (node instanceof HTMLButtonElement && !node.hasAttribute('data-copy')) node.replaceWith(...node.childNodes);
});

/** HTML in a text is allowed, but nothing that reaches beyond the text's own place: a `<style>` counts
 *  for the whole page, `style="position: fixed"` covers it, and a form sends what is typed anywhere. */
const LIMITS = {
  ADD_ATTR: ['target'],
  FORBID_TAGS: ['style', 'form', 'textarea', 'select', 'dialog'],
  FORBID_ATTR: ['style'],
};

const cache = new Map<string, string>();
const CACHE_MAX = 400;

/** Renders markdown; results for finished items are memoized by `cacheKey`. */
export function renderMarkdown(src: string, cacheKey?: string): string {
  if (cacheKey) {
    const hit = cache.get(cacheKey);
    if (hit !== undefined) return hit;
  }
  const html = DOMPurify.sanitize(md.parse(src, { async: false }) as string, LIMITS);
  if (cacheKey) {
    if (cache.size >= CACHE_MAX) cache.delete(cache.keys().next().value!);
    cache.set(cacheKey, html);
  }
  return html;
}

/** What a Markdown text says, on one line without its marks (previews). */
export function markdownText(src: string, cacheKey?: string): string {
  const doc = new DOMParser().parseFromString(renderMarkdown(src, cacheKey), 'text/html');
  for (const head of doc.querySelectorAll('.md-code-head')) head.remove();
  // Cells and lines that nothing but their element separates.
  for (const el of doc.querySelectorAll('br, td, th')) el.after(' ');
  return (doc.body.textContent ?? '').replace(/\s+/g, ' ').trim();
}

/** The same for a piece cut out of a Markdown text and put on one line: marks may lack their other half. */
export function excerptText(piece: string): string {
  const text = piece
    // Links cut in two, then fences, headings and quotes in the middle of the line.
    .replace(/^…([^[\]]*)\]\([^)\s]*\)/, '…$1')
    .replace(/\[([^\]]*)\]\([^)\s]*…$/, '$1…')
    .replace(/```[\w-]*/g, ' ')
    .replace(/(^|\s)(#{1,6}|>)(?=\s)/g, ' ')
    .trim();
  return markdownText(text).replace(/`|(?<=^|\s)\*\*(?=\S)|(?<![\s/])\*\*(?=[\s.,;:!?…]|$)/g, '');
}
