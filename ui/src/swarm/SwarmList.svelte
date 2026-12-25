<script lang="ts">
  // The same agents as text, for the keyboard, screen readers, and whoever prefers it.
  import HostDot from '../components/HostDot.svelte';
  import type { AgentNode, Swarm } from './model';
  import { agentName, stateName, turns } from './names';
  import RoleIcon from './RoleIcon.svelte';
  import { ROLES } from './shapes';

  let {
    swarm,
    selected,
    period,
    onselect,
  }: { swarm: Swarm; selected: string | null; period: string; onselect: (id: string) => void } = $props();

  const members = $derived.by(() => {
    const out = new Map<string, AgentNode[]>();
    for (const a of swarm.agents) {
      const list = out.get(a.parent);
      if (list) list.push(a);
      else out.set(a.parent, [a]);
    }
    for (const list of out.values()) list.sort((a, b) => b.weight - a.weight || (b.lastActivity ?? 0) - (a.lastActivity ?? 0));
    return out;
  });
  /** A host's projects, the busiest first. */
  const projects = $derived.by(() => {
    const busy = new Map([...members].map(([id, list]) => [id, list.reduce((n, a) => n + a.weight, 0)]));
    return [...swarm.groups].sort((a, b) => busy.get(b.id)! - busy.get(a.id)! || a.label.localeCompare(b.label));
  });
  const roleName = (a: AgentNode) => ROLES.find((r) => r.role === a.role)?.label;
</script>

<div class="list">
  {#each swarm.hosts as h (h.id)}
    <h2><HostDot online={h.status !== 'offline'} />{h.label}</h2>
    {#each projects.filter((g) => g.parent === h.id) as g (g.id)}
      <h3>{g.label}</h3>
      <ul>
        {#each members.get(g.id) ?? [] as a (a.id)}
          <li>
            <button class="item" class:on={a.id === selected} aria-pressed={a.id === selected} onclick={() => onselect(a.id)}>
              <RoleIcon role={a.role} />
              <span class="name">{agentName(a, swarm)}<span class="sr-only">, {roleName(a)}</span></span>
              <span class="meta num" data-state={a.state}>{stateName(a)} <span class="faint">· {turns(a)}</span></span>
            </button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="faint">{h.status === 'offline' ? 'Offline, its agents are not known here.' : h.status === 'loading' ? 'Loading…' : `No active agent ${period}.`}</p>
    {/each}
  {/each}
</div>

<style>
  .list {
    max-width: 720px;
    margin: 0 auto;
  }
  h2 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 18px 0 4px;
    font-size: var(--fs-lg);
    font-weight: 600;
  }
  h2:first-child {
    margin-top: 0;
  }
  h3 {
    margin: 12px 0 2px;
    font-size: var(--fs-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    border-bottom: 1px solid var(--border);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    min-height: 34px;
    padding: 5px 8px;
    border: 0;
    border-radius: var(--r-sm);
    background: none;
    text-align: left;
    cursor: pointer;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.on {
    background: var(--bg-active);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .meta {
    flex: none;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .meta[data-state='needs'] {
    color: var(--amber);
  }
  .meta[data-state='error'] {
    color: var(--red);
  }
  @media (max-width: 600px) {
    .item {
      flex-wrap: wrap;
      gap: 0 9px;
      min-height: 48px;
    }
    .meta {
      width: 100%;
      padding-left: 20px;
    }
  }
</style>
