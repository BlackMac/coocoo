<script lang="ts">
  import { fleet, key } from '../lib/fleet.svelte';
  import { modelName } from '../lib/format';
  import { Brain, ExternalLink, Play, RotateCcw, ShieldOff } from '../lib/icons';
  import type { AgentSummary } from '../lib/protocol';
  import { consequence, program } from '../lib/refusal';
  import { agentState } from '../lib/status';
  import { ui } from '../lib/ui.svelte';

  // The agent's model refused to answer: why, and the ways to go on. Afterwards, that another model
  // stands in and the way back.
  let { agent: a, onmodel }: { agent: AgentSummary; onmodel: () => void } = $props();

  let busy = $state(false);
  const st = $derived(agentState(a));
  const r = $derived(st === 'error' ? a.refused : undefined);
  const next = $derived(r?.next);
  const help = $derived(r && program(r));
  const between = $derived(st !== 'working' && st !== 'archived' && st !== 'paused' && st !== 'needs');

  async function use(model: string) {
    busy = true;
    try {
      const summary = await fleet.call('agents.setModel', { id: a.id, model }, a.hostId, 60_000);
      fleet.agents[key(a.hostId, a.id)] = summary;
    } catch (err) {
      ui.error('Could not go on with that model', err);
    } finally {
      busy = false;
    }
  }
</script>

{#if r}
  <div class="refusal" role="status">
    <span class="text">
      <ShieldOff size={15} />
      <span>
        <strong>{a.error ?? 'The model refused to answer.'}</strong>
        {#if r.obstacle}The agent did not go on by itself: {r.obstacle}.{/if}
        {#if r.category === 'reasoning_extraction'}Another model rarely helps here: change the message.
        {:else if next}{consequence(r, next)}
        {:else if r.again}The agent stays where it is until you decide.{/if}
        {#if help}
          <a href={help.url} target="_blank" rel="noopener noreferrer">{help.name}<ExternalLink size={11} /></a>
        {/if}
      </span>
    </span>
    <span class="acts">
      {#if next}<button class="btn sm primary" disabled={busy} title={next.model} onclick={() => use(next.model)}><Play size={12} />Continue with {next.name}</button>{/if}
      <button class="btn sm" disabled={busy} onclick={onmodel}><Brain size={13} />Another model</button>
    </span>
  </div>
{:else if a.standIn && between}
  {@const first = a.standIn.insteadOf}
  <div class="stand">
    <span class="ellipsis" title="{modelName(first)} refused. Until the next fresh context, {modelName(a.model)} stands in">{modelName(a.model)} stands in</span>
    <button class="btn ghost sm" disabled={busy} title={first} onclick={() => use(first)}><RotateCcw size={12} />Back to {modelName(first)}</button>
  </div>
{/if}

<style>
  .refusal {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 8px 10px;
    border: 1px solid color-mix(in srgb, var(--amber) 35%, var(--border));
    border-radius: var(--r-lg);
    background: var(--amber-soft);
    font-size: var(--fs-sm);
  }
  .text {
    display: flex;
    gap: 8px;
    flex: 1 1 320px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .text strong {
    font-weight: 600;
  }
  .text > :global(svg) {
    flex: none;
    margin-top: 2px;
    color: var(--amber);
  }
  a {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--text);
    text-decoration: underline;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .stand {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 4px;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .stand .btn {
    flex: none;
  }
</style>
