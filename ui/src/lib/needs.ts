// “Needs you”: what waits for the user on all hosts, in a fixed order. Pure functions over what the
// fleet store holds (`npm test`); agents cannot push an entry ahead of others, except by a reason
// why it is urgent, which the user can take back.

import type { AgentSummary, Need, UiRequest } from './protocol';

export type NeedsKind = 'question' | 'decision' | 'todo' | 'stopped';

/** One thing that waits for the user: a dialog, an entry agents added, or an agent that stopped. */
export interface NeedsItem {
  /** Stable while it is open. */
  key: string;
  kind: NeedsKind;
  host: string;
  /** Since when. */
  ts: number;
  need?: Need;
  /** The dialog, with the agent that opened it. */
  request?: UiRequest;
  /** What an agent that passed the dialog on wrote, and who that is. */
  note?: { text: string; from?: AgentSummary };
  agent?: AgentSummary;
  /** The user put it off until then. */
  until?: number;
  /** Its host is offline: shown as it was, without buttons. */
  offline?: boolean;
}

export interface Arranged {
  urgent: NeedsItem[];
  /** At most `NOW`. */
  now: NeedsItem[];
  /** Entries for a later day, the next one first. */
  dated: NeedsItem[];
  /** The rest in its order, then what was put off. */
  later: NeedsItem[];
}

/** So many at once; the next one moves up when one is settled. */
export const NOW = 3;
/** Without a coordinator to look after it, an entry this old is asked about. */
export const STALE_MS = 14 * 86_400_000;

const two = (n: number) => String(n).padStart(2, '0');

/** The local calendar day of `ms`, like `Need.due`. */
export function dayOf(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** Local midnight before `ms`. */
export const dayStart = (ms: number) => new Date(ms).setHours(0, 0, 0, 0);

/** Tomorrow at eight, when what was put off comes back. */
export function tomorrow(now: number): number {
  const d = new Date(now);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1, 8).getTime();
}

const clock = (ms: number) => `${new Date(ms).getHours()}:${two(new Date(ms).getMinutes())}`;
/** Local time `h` on the calendar day `day` (`YYYY-MM-DD`). */
function on(day: string, h: number): number {
  const [y, m, d] = day.split('-').map(Number);
  return new Date(y, m - 1, d, h).getTime();
}

/** The day an entry is due: a moment is on whatever day it is here. */
export const dueDay = (n?: Need) => (n?.dueAt ? dayOf(n.dueAt) : n?.due);

/** `today`, `tomorrow` or `Fri, 8 Jan`. */
function dayLabel(day: string, now: number): string {
  if (day === dayOf(now)) return 'today';
  if (day === dayOf(tomorrow(now))) return 'tomorrow';
  const at = on(day, 0);
  const year = day.slice(0, 4) === dayOf(now).slice(0, 4) || Math.abs(at - now) < 180 * 86_400_000 ? undefined : 'numeric';
  return new Date(at).toLocaleDateString('en-GB', { weekday: 'short', day: 'numeric', month: 'short', year });
}
const timeLabel = (ms: number, now: number) => `${dayLabel(dayOf(ms), now)} ${clock(ms)}`;

/** `today 18:00`, `tomorrow` or `Fri, 8 Jan`: when an entry is due. */
export const dueLabel = (n: Need, now: number) => (n.dueAt ? timeLabel(n.dueAt, now) : n.due ? dayLabel(n.due, now) : '');
export const overdue = (n: Need, now: number) => (n.dueAt ? n.dueAt < now : !!n.due && n.due < dayOf(now));
/** What a reminder says; without the task itself, as it may show on a locked screen. */
export const dueTitle = (at: number, now: number) => `${at > now ? 'Due at' : 'Was due at'} ${clock(at)}`;

/** The hour at which what is due on a day is back at the latest. */
const DUE_HOUR = 18;
/** Until when “Later” puts `n` off: tomorrow at eight, but never beyond what it is due. `undefined`:
 *  there is no time left. The host has the last word (`needs.snooze`). */
export function laterUntil(n: Need | undefined, now: number): number | undefined {
  const until = tomorrow(now);
  if (!n?.due || overdue(n, now)) return until;
  const latest = n.dueAt ? (n.remindAt ?? n.dueAt) : on(n.due, DUE_HOUR);
  return until <= latest ? until : latest > now ? latest : undefined;
}
/** `today 17:45`: when something put off is back. */
export const backLabel = timeLabel;

export const isUrgent = (i: NeedsItem) => !!i.need?.urgent;
export const putOff = (i: NeedsItem, now: number) => !isUrgent(i) && !!i.until && i.until > now;
/** An agent does nothing until this is settled. */
export const blocks = (i: NeedsItem) => i.kind === 'question' || i.kind === 'stopped';

/** 0: due today or earlier, 1: an agent waits or stopped, 2: the rest. */
function rank(i: NeedsItem, today: string): number {
  const due = dueDay(i.need);
  if (due && due <= today) return 0;
  return blocks(i) ? 1 : 2;
}

/** The fixed order: urgent, due, an agent waits, the rest; within each by the time of day it is due,
 *  then the oldest first. */
export function arrange(items: NeedsItem[], now: number): Arranged {
  const today = dayOf(now);
  const oldest = (a: NeedsItem, b: NeedsItem) => a.ts - b.ts || a.key.localeCompare(b.key);
  const out: Arranged = { urgent: [], now: [], dated: [], later: [] };
  const open: NeedsItem[] = [];
  const off: NeedsItem[] = [];
  for (const i of unique(items)) {
    if (isUrgent(i)) out.urgent.push(i);
    else if (putOff(i, now)) off.push(i);
    else if ((dueDay(i.need) ?? '') > today) out.dated.push(i);
    else open.push(i);
  }
  out.urgent.sort(oldest);
  const time = (i: NeedsItem) => i.need?.dueAt ?? Infinity;
  const sooner = (a: NeedsItem, b: NeedsItem) => (time(a) === time(b) ? 0 : time(a) - time(b));
  open.sort((a, b) => rank(a, today) - rank(b, today) || sooner(a, b) || oldest(a, b));
  out.now = open.slice(0, NOW);
  out.dated.sort((a, b) => dueDay(a.need)!.localeCompare(dueDay(b.need)!) || sooner(a, b) || oldest(a, b));
  out.later = [...open.slice(NOW), ...off.sort((a, b) => a.until! - b.until! || oldest(a, b))];
  return out;
}

/** Hosts refuse two entries about one pull request each for itself; over all hosts the oldest
 *  stands for them, an urgent one first. */
function unique(items: NeedsItem[]): NeedsItem[] {
  const byPr = new Map<string, NeedsItem>();
  for (const i of items) {
    const pr = i.need?.pr;
    if (!pr) continue;
    const other = byPr.get(pr);
    if (!other || Number(isUrgent(i)) - Number(isUrgent(other)) > 0 || (isUrgent(i) === isUrgent(other) && i.ts < other.ts)) byPr.set(pr, i);
  }
  return items.filter((i) => !i.need?.pr || byPr.get(i.need.pr) === i);
}

/** What the folded “Later” says about itself. */
export function laterLine(later: NeedsItem[], now: number, age: (ts: number) => string): { title: string; detail: string } {
  const n = later.length;
  const oldest = Math.min(...later.map((i) => i.ts));
  const waiting = later.filter(blocks).length;
  const back = later.filter((i) => putOff(i, now) && i.until! <= tomorrow(now)).length;
  const parts = [waiting ? `${waiting} agent${waiting === 1 ? ' is' : 's are'} waiting` : 'No agent is waiting'];
  if (back) parts.push(`${back} back by tomorrow`);
  return { title: `${n} more, oldest ${age(oldest)}`, detail: parts.join(', ') };
}

const BY_ITSELF = new Set(['merged', 'prClosed', 'cardDone', 'cardGone', 'agentGone']);
/** Closed without the user's doing here. */
export const closedItself = (n: Need) => !!n.closed && BY_ITSELF.has(n.closed.why);

/** How an entry was settled, for “Done today”. */
export function outcome(n: Need): string {
  const c = n.closed;
  switch (c?.why) {
    case 'answered':
      return `You answered “${c.answer}”`;
    case 'done':
      return n.kind === 'todo' ? 'You ticked it off' : 'You closed it without an answer';
    case 'agent':
      return c.note ? `${n.author.title}: ${c.note}` : `Closed by ${n.author.title}`;
    case 'merged':
      return 'Pull request merged';
    case 'prClosed':
      return 'Pull request closed without a merge';
    case 'cardDone':
      return 'Card done';
    case 'cardGone':
      return 'Card deleted';
    case 'agentGone':
      return 'The agent that asked is gone';
    default:
      return '';
  }
}

/** What an entry says about its pull request while GitHub cannot merge it; nothing else happens to it. */
export const conflictLine = (n: Need) => (!n.conflict || n.closed ? undefined : n.conflict.to ? `Has conflicts, ${n.conflict.to.title} is told` : 'Has conflicts');

/** `#128` of a pull request's address. */
export const prNumber = (url: string) => `#${url.split('/').pop()}`;
/** Where a link leads, shown with it. */
export function linkHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
