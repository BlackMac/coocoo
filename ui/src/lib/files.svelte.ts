// Pictures and HTML drafts from a host, loaded once and kept: of the Feed, of running pages, of
// entries of “Needs you”, of cards and their refinements, of user messages and tool results.
//
// Pictures come over HTTP (`GET /api/picture`), HTML and everything of the desktop app, which is on
// the daemon's own computer, over the WebSocket. Few load at a time, and where they are attached with
// `whenNear` only once they are about to be seen.

import { untrack } from 'svelte';
import { fleet } from './fleet.svelte';
import { RpcError } from './client';
import { fetchPicture, Gone, Loader } from './loader';
import type { Attachment, FeedImage, ParamsOf, RunningPage, TimelineImage } from './protocol';

type FileMethod = 'feed.image' | 'pages.image' | 'needs.picture' | 'agents.image' | 'boards.cardImage' | 'boards.attachment';

/** Where a file is. */
export interface Source {
  /** Its key into `files`. */
  key: string;
  host: string;
  method: FileMethod;
  params: ParamsOf<FileMethod>;
  /** An HTML draft, kept as its source. */
  html?: boolean;
  /** Tells files of the same name apart. */
  version?: string;
  /** At most so many pixels wide. */
  width?: number;
}

/** Addresses of pictures and sources of HTML drafts by key. Not there: it loads, or nobody wanted it
 *  yet; `''`: it could not be loaded. */
export const files = $state<Record<string, string>>({});

const loader = new Loader(
  (key) => !!untrack(() => files[key]),
  (key, value) => {
    if (value === undefined) delete files[key];
    else files[key] = value;
  },
);

async function fetchFile({ host, method, params, html, version, width }: Source, signal: AbortSignal, tries: number): Promise<string> {
  const { api } = fleet;
  // The desktop app and the development server are another origin than the daemon.
  if (!html && api && new URL(api.base).origin === location.origin) {
    const query = new URLSearchParams({ host: host || fleet.homeId, method, params: JSON.stringify(params) });
    if (version) query.set('version', version);
    if (width) query.set('width', String(width));
    return fetchPicture(api.base, `/api/picture?${query}`, api.token, signal, tries);
  }
  try {
    const { mime, data } = await fleet.call(method, params, host, 60_000);
    return mime === 'text/html' ? new TextDecoder().decode(Uint8Array.from(atob(data), (c) => c.charCodeAt(0))) : `data:${mime};base64,${data}`;
  } catch (err) {
    throw err instanceof RpcError && ['not_found', 'invalid_params', 'unknown_method', 'forbidden'].includes(err.code) ? new Gone(err.message) : err;
  }
}

/** Wants the file until the returned function is called. `first`: before all others. */
export const want = (source: Source, first = false) => untrack(() => loader.want(source.key, (signal, tries) => fetchFile(source, signal, tries), first));

/** Starts loading it, in view or not, and returns its key into `files`. */
export function load(source: Source): string {
  want(source);
  return source.key;
}

/** Tries a file again that could not be loaded. */
export const again = (source: Source) => loader.again(source.key);

/** The same picture at most `width` pixels wide, for where it is shown small. */
export const small = (source: Source, width = 480): Source => (source.html ? source : { ...source, key: `${source.key}:${width}`, width });

const near = new Map<string, (el: Element) => () => void>();

/** `{@attach whenNear(source)}`: wants the file while the element is in view or about to be. */
export function whenNear(source: Source): (el: Element) => () => void {
  // The same one for the same file: an element is not watched anew whenever its list is.
  let attach = near.get(source.key);
  if (!attach) near.set(source.key, (attach = (el) => watch(el, source)));
  return attach;
}

function watch(el: Element, source: Source): () => void {
  let release: (() => void) | undefined;
  const seen = new IntersectionObserver(
    (entries) => {
      if (entries.at(-1)!.isIntersecting) release ??= want(source);
      else release = void release?.();
    },
    // What scrolls inside the page cuts the margin off, unless it is the root itself.
    { root: scroller(el), rootMargin: '60%' },
  );
  seen.observe(el);
  return () => {
    seen.disconnect();
    release?.();
  };
}

function scroller(el: Element): Element | null {
  for (let at = el.parentElement; at && at !== document.body; at = at.parentElement) {
    const { overflowX, overflowY } = getComputedStyle(at);
    if (/auto|scroll/.test(overflowX + overflowY)) return at;
  }
  return null;
}

$effect.root(() => {
  $effect(() => {
    if (fleet.conn === 'open') loader.restart();
  });
});
window.addEventListener('online', () => loader.restart());
document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && loader.again());

/**
 * A card's file. `version` tells files with the same name apart (a new refinement, a re-added image).
 */
export function cardFile(host: string, projectId: string, cardId: string, kind: 'attachment' | 'image', a: Attachment, version: string | number): Source {
  return {
    key: `${host}:${cardId}:${kind}:${version}:${a.name}`,
    host,
    method: kind === 'image' ? 'boards.cardImage' : 'boards.attachment',
    params: { projectId, cardId, name: a.name },
    html: a.mime === 'text/html',
    version: String(version),
  };
}

/** A picture or draft of an entry of “Needs you”. */
export const needPicture = (host: string, id: string, f: { name: string; mime: string }): Source => ({
  key: `${host}:need:${id}:${f.name}`,
  host,
  method: 'needs.picture',
  params: { id, name: f.name },
  html: f.mime === 'text/html',
});

/** An image of an agent's timeline (user message, tool result). */
export const agentImage = (host: string, id: string, img: TimelineImage): Source => ({ key: `${host}:agent:${id}:${img.name}`, host, method: 'agents.image', params: { id, name: img.name } });

export const feedImage = (host: string, id: string, img: FeedImage): Source => ({ key: `${host}:feed:${id}:${img.name}`, host, method: 'feed.image', params: { id, name: img.name } });

/** The picture of a running page that was taken last. */
export const pageImage = (p: RunningPage): Source => ({ key: `${p.hostId}:page:${p.id}:${p.picture}`, host: p.hostId, method: 'pages.image', params: { id: p.id }, version: String(p.picture) });
