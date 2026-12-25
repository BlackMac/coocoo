// The words for an example from the user's own numbers (`improver.example`).

import type { ImproverExample, Rate } from '../lib/protocol';

export interface ExamplePost {
  kind: 'finding' | 'result';
  title: string;
  text: string;
  metric: { value: string; before?: string; label: string };
}

const TOOLS: Record<string, [title: string, attempts: string]> = {
  edit: ['Changing files', 'attempts to change a file failed'],
  write: ['Writing files', 'attempts to write a file failed'],
  read: ['Reading files', 'attempts to read a file failed'],
  grep: ['Searching files', 'searches in files failed'],
};

const count = (n: number) => n.toLocaleString('en-US');
const of = (r: Rate) => `${count(r.errors)} of ${count(r.calls)}`;

/** `1 in 48`; as counted when that would say little. */
export function rate(r: Rate): string {
  const n = Math.round(r.calls / r.errors);
  return r.errors && n > 1 ? `1 in ${count(n)}` : of(r);
}

/** `8 hours and 15 minutes`. */
export function span(ms: number): string {
  const minutes = Math.max(1, Math.round(ms / 60_000));
  const some = (n: number, unit: string) => (n ? `${n} ${unit}${n === 1 ? '' : 's'}` : '');
  return [some(Math.floor(minutes / 60), 'hour'), some(minutes % 60, 'minute')].filter(Boolean).join(' and ');
}

/** `undefined`: about a tool this version has no words for. */
export function examplePost(e: ImproverExample): ExamplePost | undefined {
  if (e.kind === 'waits') {
    return {
      kind: 'finding',
      title: 'Some questions wait a long time for you',
      metric: { value: `${count(e.long)} of ${count(e.answered)}`, label: 'questions waited more than 15 minutes for your answer' },
      text: `You answered half of them within about ${span(e.median)}. The longest waited ${span(e.longest)}.`,
    };
  }
  const words = TOOLS[e.tool];
  if (!words) return;
  const [title, label] = words;
  if (!e.before) {
    return { kind: 'finding', title: `${title} fails often`, metric: { value: rate(e.now), label }, text: `In the last ${e.days} days it was ${of(e.now)}.` };
  }
  const better = e.now.errors / e.now.calls < e.before.errors / e.before.calls;
  return {
    kind: better ? 'result' : 'finding',
    title: `${title} fails ${better ? 'less' : 'more'} often now`,
    metric: { before: rate(e.before), value: rate(e.now), label },
    text: `Before an update of omp, the engine that runs your agents, ${of(e.before)} attempts failed. Since then it is ${of(e.now)}, with the same model.`,
  };
}
