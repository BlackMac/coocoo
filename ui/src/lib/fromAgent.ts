// What other agents wrote in a chat (`TimelineItem.from`): its heading, and whether it stands out.

import type { FromAgent } from './protocol';

export type Tone = 'plain' | 'error' | 'question' | 'stopped';

export function tone(f: FromAgent): Tone {
  return f.kind === 'error' ? 'error' : f.kind === 'waiting' ? 'question' : f.kind === 'aborted' ? 'stopped' : 'plain';
}

export function heading(f: FromAgent): string {
  switch (f.kind) {
    case 'finished':
      return `Report from ${f.title}, ${f.more ? 'still working' : 'finished'}`;
    case 'aborted':
      return `${f.title} was stopped`;
    case 'error':
      return `${f.title} ended with an error`;
    case 'waiting':
      return `${f.title} has a question`;
    case 'closed':
      return `Question of ${f.title} is settled`;
    default:
      return `Message from ${f.lead === 'fleet' ? 'the Fleet Coordinator' : f.lead === 'improver' ? 'the Improver' : f.title}`;
  }
}
