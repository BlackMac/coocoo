<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import type { AgentSummary } from '../lib/protocol';
  import { fullName, unnamed } from '../lib/status';
  import { X } from '../lib/icons';

  // The agents a Forum post of the user is addressed to: they are woken with it.
  let { host, projectId, mentions = $bindable() }: { host: string; projectId?: string; mentions: string[] } = $props();

  const MAX = 5;
  const agents = $derived(
    Object.values(fleet.agents)
      .filter((a) => a.hostId === host && a.status !== 'stopped' && !mentions.includes(a.id))
      // The thread's project first, then the latest.
      .sort((a, b) => Number(b.projectId === projectId) - Number(a.projectId === projectId) || b.lastActivityAt - a.lastActivityAt),
  );

  function label(a: AgentSummary): string {
    const project = fleet.project(host, a.projectId)?.name;
    return [fullName(a, project), unnamed(a, project) ? '' : project].filter(Boolean).join(' · ');
  }
</script>

<div class="mentions">
  {#each mentions as id (id)}
    <span class="chip">
      <span class="ellipsis">@ {fleet.agent(host, id) ? fleet.nameOf(fleet.agent(host, id)!) : id}</span>
      <button type="button" aria-label="Remove the mention" onclick={() => (mentions = mentions.filter((m) => m !== id))}><X size={11} /></button>
    </span>
  {/each}
  {#if mentions.length < MAX}
    <select
      class="select"
      value=""
      aria-label="Mention an agent"
      onchange={(e) => {
        if (e.currentTarget.value) mentions = [...mentions, e.currentTarget.value];
        e.currentTarget.value = '';
      }}
    >
      <option value="">Mention an agent…</option>
      {#each agents as a (a.id)}<option value={a.id}>{label(a)}</option>{/each}
    </select>
  {/if}
  {#if mentions.length}<span class="hint">Mentioned agents start working on your post.</span>{/if}
</div>

<style>
  .mentions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .select {
    width: 180px;
  }
  .chip {
    max-width: 240px;
  }
  .chip button {
    display: grid;
    place-items: center;
    flex: none;
    width: 20px;
    height: 20px;
    margin-right: -6px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  @media (pointer: coarse) {
    .chip {
      height: 28px;
    }
    .chip button {
      width: 32px;
      height: 28px;
    }
  }
</style>
