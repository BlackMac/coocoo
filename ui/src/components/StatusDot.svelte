<script lang="ts">
  import type { AgentSummary } from '../lib/protocol';
  import type { AgentState } from '../lib/status';
  import { STATE_LABEL } from '../lib/status';
  import { fleet } from '../lib/fleet.svelte';

  // With `agent`, a ring around the dot says that other agents work for it (its `awaiting`):
  // blue while they work, amber when one waits for the user, red after an error. Its own work wins.
  let { state, size = 8, agent }: { state: AgentState; size?: number; agent?: AgentSummary } = $props();

  const d = $derived(agent && state !== 'working' ? fleet.delegation(agent) : undefined);
  const extra = $derived(d?.label ?? (agent && fleet.waitLine(agent)));
  const name = $derived(agent && state === 'paused' ? fleet.stateLabel(agent) : STATE_LABEL[state]);
  const label = $derived(extra ? `${name} · ${extra}` : name);
</script>

<span class="dot" data-state={state} data-delegated={d?.state} style:--s="{size}px" title={label} role="img" aria-label={label}></span>

<style>
  .dot {
    position: relative;
    display: inline-block;
    flex: none;
    width: var(--s);
    height: var(--s);
    border-radius: 50%;
    background: var(--c);
    --c: var(--text-3);
  }
  [data-state='needs'] {
    --c: var(--amber);
  }
  [data-state='error'] {
    --c: var(--red);
  }
  [data-state='review'] {
    --c: var(--green);
  }
  [data-state='working'] {
    --c: var(--blue);
  }
  [data-state='working']::after {
    content: '';
    position: absolute;
    inset: -3px;
    border-radius: 50%;
    border: 1.5px solid var(--c);
    opacity: 0;
    animation: pulse 1.8s var(--ease) infinite;
  }
  /* It goes on by itself: the blue of work, without the pulse. */
  [data-state='paused'] {
    background: transparent;
    box-shadow: inset 0 0 0 2px var(--blue);
  }
  [data-state='hibernated'],
  [data-state='archived'] {
    background: transparent;
    box-shadow: inset 0 0 0 1.5px var(--text-3);
  }
  [data-state='archived'] {
    opacity: 0.55;
  }
  /* Agents working for it: a steady ring, so it does not read as working itself. */
  [data-delegated]::before {
    content: '';
    position: absolute;
    inset: -3.5px;
    border-radius: 50%;
    border: 1.5px solid var(--dc);
    --dc: var(--blue);
  }
  [data-delegated='working']::before {
    animation: breathe 2.4s ease-in-out infinite;
  }
  [data-delegated='needs']::before {
    --dc: var(--amber);
  }
  [data-delegated='error']::before {
    --dc: var(--red);
  }
  @keyframes pulse {
    0% {
      transform: scale(0.6);
      opacity: 0.7;
    }
    80%,
    100% {
      transform: scale(1.25);
      opacity: 0;
    }
  }
  @keyframes breathe {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.35;
    }
  }
</style>
