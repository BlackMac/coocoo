// What switching the Improver on starts from, in its introduction and in Config.

import { fleet } from '../lib/fleet.svelte';
import type { ImproverMode } from '../lib/protocol';

export const MODES: { id: ImproverMode; label: string; text: string }[] = [
  { id: 'suggest', label: 'Only suggest', text: 'It puts cards into the inbox of the project concerned. You decide what becomes of them.' },
  {
    id: 'arrange',
    label: 'Arrange small things itself',
    text: "Only what is small, reversible and tested: a project's coordinator may take its order on directly, and that project's rules go first.",
  },
];
export const NO_LOCK =
  'Either way its instructions tell it to ask you before releases, restarts, deletions and anything that costs money. That is an instruction, not a lock: like every agent it can run commands on its host.';

/** What rounds cost so far where they were measured, in dollars at API prices. Add up new
 *  measurements here; the introduction words them. */
export const MEASURED = { rounds: 2, from: 0.65, to: 1.34, when: 'December 2026' };

/** The Improver of `hostId` as it was last set up, or the defaults. */
export function improverSetup(hostId: string) {
  const home = fleet.improvers[hostId]?.home;
  const record = home ? fleet.coordinator(hostId, home.projectId) : undefined;
  const agent = record ? fleet.agent(hostId, record.agentId) : undefined;
  return {
    home,
    record,
    seed: {
      times: record ? [record.time, ...(record.moreTimes ?? [])] : ['08:00', '18:00'],
      mode: home?.mode ?? ('suggest' as ImproverMode),
      model: agent?.model ?? '',
      thinking: agent?.thinking ?? '',
      host: home ? (home.host ?? hostId) : 'auto',
    },
  };
}
