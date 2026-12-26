// Reports of other agents that need nothing from the user, and what the agent said about them: which
// items of a transcript fold into one line. The daemon decides what is quiet (`TimelineItem.quiet`).

import type { TimelineItem } from './protocol';

/** `items[start..=end]`: stretches that follow each other directly are one. */
export interface Fold {
  start: number;
  end: number;
  reports: number;
  since: number;
  /** The answers that end its stretches, oldest first. */
  marks: TimelineItem[];
}

/** `open`: ids of answers whose stretch stays unfolded. */
export function folds(items: TimelineItem[], open: Record<string, boolean> = {}): Fold[] {
  const out: Fold[] = [];
  for (let end = 0; end < items.length; end++) {
    const quiet = items[end].quiet;
    if (!quiet || open[items[end].id]) continue;
    let start = end;
    while (start > 0 && items[start - 1].seq >= quiet.from) start--;
    // What came in between without being part of it (`/context` of the user, an error) must be seen.
    if (items.slice(start, end).some((i) => i.kind === 'error' || (i.kind === 'user' && i.seq !== quiet.from))) continue;
    const last = out.at(-1);
    if (last && last.end >= start) continue;
    if (last?.end === start - 1) {
      last.end = end;
      last.reports += quiet.reports;
      last.marks.push(items[end]);
    } else out.push({ start, end, reports: quiet.reports, since: quiet.since, marks: [items[end]] });
  }
  return out;
}

/** The first line of a Markdown text that says something, without its markup. */
export function firstLine(text: string): string {
  for (const line of text.split('\n')) {
    const plain = line
      .replace(/^\s*(?:(?:#{1,6}|>|[-*+]|\d+[.)])\s+)*/, '')
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/\*\*|__|`|~~/g, '')
      .replace(/(^|\s)[*_](\S(?:.*?\S)?)[*_](?=\W|$)/g, '$1$2')
      .trim();
    if (/[\p{L}\p{N}]/u.test(plain)) return plain.slice(0, 240);
  }
  return '';
}

/** “11:32 – 13:41”, with the day where it is not `now`'s. */
export function span(since: number, until: number, now = Date.now()): string {
  const day = (ts: number) => new Date(ts).toDateString();
  const time = (ts: number, dated: boolean) =>
    new Date(ts).toLocaleString([], { ...(dated ? { day: 'numeric', month: 'short' } : {}), hour: '2-digit', minute: '2-digit' });
  const from = time(since, day(since) !== day(now));
  const to = time(until, day(until) !== day(since));
  return time(since, true) === time(until, true) ? from : `${from} – ${to}`;
}
