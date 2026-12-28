// The introductions of features there are, in the order in which they come when several are due.
// `lib/intro.svelte.ts` decides when one is shown; each stays in Settings and the command palette.

import { ownExample } from './improver/own-example.svelte';
import { Network, Sprout } from './lib/icons';
import type { Introduction } from './lib/intro.svelte';

export const INTRODUCTIONS: (Introduction & { label: string; question: string; icon: typeof Sprout })[] = [
  {
    name: 'improver',
    label: 'Improver',
    question: 'What is the Improver?',
    icon: Sprout,
    dialog: () => ({ kind: 'intro.improver' }),
    prepare: () => ownExample.load(),
  },
  {
    name: 'coordinator',
    label: 'Project coordinator',
    question: 'What is a project coordinator?',
    icon: Network,
    dialog: (about) => ({ kind: 'intro.coordinator', ...about }),
  },
];
