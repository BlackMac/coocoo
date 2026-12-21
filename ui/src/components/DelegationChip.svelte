<script lang="ts">
  import type { Delegation } from '../lib/status';

  // "2 working for it": the agents an agent handed work to and is owed a report by. With
  // `onclick` a button (the agent view opens its Subagents tab with it).
  let { d, onclick }: { d: Delegation; onclick?: () => void } = $props();

  const text = $derived(`${d.agents.length} working for it`);
</script>

{#if onclick}
  <button class="deleg" data-state={d.state} title="{d.label} · show them" aria-label="{d.label}. Show them" {onclick}><i></i>{text}</button>
{:else}
  <span class="deleg" data-state={d.state} title={d.label}><i></i>{text}</span>
{/if}

<style>
  .deleg {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex: none;
    padding: 1px 7px 1px 5px;
    border: 1px solid color-mix(in srgb, var(--dc) 35%, transparent);
    border-radius: 999px;
    background: color-mix(in srgb, var(--dc) 8%, transparent);
    color: var(--dc);
    font: inherit;
    font-size: var(--fs-xs);
    white-space: nowrap;
    --dc: var(--blue);
  }
  button.deleg {
    cursor: pointer;
  }
  button.deleg:hover {
    background: color-mix(in srgb, var(--dc) 16%, transparent);
  }
  [data-state='needs'] {
    --dc: var(--amber);
  }
  [data-state='error'] {
    --dc: var(--red);
  }
  i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    box-shadow: inset 0 0 0 1.5px var(--dc);
  }
</style>
