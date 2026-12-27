<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { Brain, CirclePause, Play } from '../lib/icons';
  import type { AgentSummary } from '../lib/protocol';
  import { ui } from '../lib/ui.svelte';

  // A provider's limit holds the agent back: until when, and what the user can do about it. To stop
  // it there is the composer's button.
  let { agent: a, onmodel }: { agent: AgentSummary; onmodel: () => void } = $props();

  let busy = $state(false);

  async function goOn() {
    busy = true;
    try {
      await fleet.call('agents.resume', { id: a.id }, a.hostId);
    } catch (err) {
      ui.error('Could not go on', err);
    } finally {
      busy = false;
    }
  }
</script>

{#if a.paused}
  <div class="pause" role="status">
    <span class="text">
      <CirclePause size={15} />
      {#if a.paused.reserve}
        <span><strong>{fleet.stateLabel(a)}</strong>: little is left of the usage window of {a.paused.provider}, which is kept for you. The agent starts by itself then.</span>
      {:else}
        <span><strong>{fleet.stateLabel(a)}</strong>: a usage limit of {a.paused.provider} is reached. {a.paused.turn ? 'The agent goes on by itself then.' : 'What waits goes to the agent then.'}</span>
      {/if}
    </span>
    <span class="acts">
      <button class="btn sm" disabled={busy} title={a.paused.reserve ? 'Start it now with what is left' : 'Try it now, e.g. when the limit was lifted'} onclick={goOn}><Play size={12} />{a.paused.reserve ? 'Start now' : 'Go on now'}</button>
      <button class="btn sm" onclick={onmodel}><Brain size={13} />Another model</button>
    </span>
  </div>
{/if}

<style>
  .pause {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    padding: 7px 10px;
    border: 1px solid color-mix(in srgb, var(--blue) 30%, var(--border));
    border-radius: var(--r-lg);
    background: var(--blue-soft);
    font-size: var(--fs-sm);
  }
  .text {
    display: flex;
    gap: 8px;
    flex: 1 1 260px;
    min-width: 0;
  }
  .text :global(svg) {
    flex: none;
    margin-top: 2px;
    color: var(--blue);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
</style>
