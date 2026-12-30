<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import type { AgentSummary } from '../lib/protocol';
  import { STATE_LABEL, agentState, fullName, unnamed } from '../lib/status';
  import { href, router } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import { ChevronRight, Menu, Network, Plus, Search } from '../lib/icons';
  import HostDot from './HostDot.svelte';
  import StatusDot from './StatusDot.svelte';

  let { onnew }: { onnew: () => void } = $props();

  interface Crumb {
    label: string;
    href?: string;
    online?: boolean;
    /** Of a project: its coordinator, unless its chat is the page itself. */
    lead?: AgentSummary;
  }

  function leadOf(host: string, projectId: string): AgentSummary | undefined {
    const c = fleet.coordinator(host, projectId);
    const a = c?.enabled ? fleet.agent(host, c.agentId) : undefined;
    return a && a.status !== 'stopped' ? a : undefined;
  }

  const crumbs = $derived.by<Crumb[]>(() => {
    const r = router.route;
    if (r.name === 'overview') return [{ label: 'Overview' }];
    if (r.name === 'feed') return [{ label: 'Feed' }];
    if (r.name === 'improver') return [{ label: 'Improver' }];
    if (r.name === 'stats') return [{ label: 'Overview', href: '#/' }, { label: 'Stats' }];
    if (r.name === 'workflows') return [{ label: 'Overview', href: '#/' }, { label: 'Workflows' }];
    if (r.name === 'swarm') return [{ label: 'Swarm' }];
    if (r.name === 'forum') return r.id ? [{ label: 'Forum', href: href({ name: 'forum', host: r.host }) }, { label: 'Thread' }] : [{ label: 'Forum' }];
    if (r.name === 'settings') return [{ label: 'Hosts & Settings' }];
    if (r.name === 'vibe') return [{ label: 'Vibe' }];
    const h = fleet.host(r.host);
    const hostCrumb: Crumb = { label: h?.name ?? r.host, href: '#/settings', online: h?.online ?? false };
    if (r.name === 'project') {
      const p = fleet.project(r.host, r.id);
      return [hostCrumb, { label: p?.name ?? r.id, lead: leadOf(r.host, r.id) }];
    }
    const a = fleet.agent(r.host, r.id);
    const p = a?.projectId ? fleet.project(r.host, a.projectId) : undefined;
    const out = [hostCrumb];
    if (p) {
      const lead = leadOf(r.host, p.id);
      out.push({ label: p.name, href: href({ name: 'project', host: r.host, id: p.id }), lead: lead?.id === r.id ? undefined : lead });
    }
    out.push({ label: !a ? r.id : p && unnamed(a, p.name) ? 'Coordinator' : fleet.nameOf(a) });
    return out;
  });
</script>

{#snippet leadLink(a: AgentSummary)}
  {@const project = fleet.project(a.hostId, a.projectId)?.name}
  {@const state = agentState(a)}
  {@const busy = state === 'working' || state === 'needs'}
  {@const label = `${fullName(a, project)}${busy ? ` · ${STATE_LABEL[state]}` : ''}`}
  <a class="lead" href={href({ name: 'agent', host: a.hostId, id: a.id })} title={label} aria-label={label}>
    <span class="ico"><Network size={14} />{#if busy}<span class="state"><StatusDot {state} size={6} /></span>{/if}</span>
    <span class="name ellipsis">{unnamed(a, project) ? 'Coordinator' : fleet.nameOf(a)}</span>
  </a>
{/snippet}

<header class="hdr">
  <button class="btn ghost icon menu" aria-label="Open navigation" onclick={() => (ui.drawerOpen = true)}><Menu size={16} /></button>
  <!-- Phones show only one crumb: the page's own title is already in its header, so the parent
       (project of an agent, host of a project) is shown instead, and the project's coordinator. -->
  <nav class="crumbs" class:nested={crumbs.length > 1} aria-label="Breadcrumb">
    {#each crumbs as c, i (i)}
      {#if i > 0}<ChevronRight size={13} class="sep" />{/if}
      {#if c.href}
        <a href={c.href} class="crumb link" class:parent={i === crumbs.length - 2}>
          {#if c.online !== undefined}<HostDot online={c.online} />{/if}
          <span class="ellipsis">{c.label}</span>
        </a>
      {:else}
        <span class="crumb current ellipsis" aria-current="page">{c.label}</span>
      {/if}
      {#if c.lead}{@render leadLink(c.lead)}{/if}
    {/each}
  </nav>
  <button class="search" onclick={() => (ui.paletteOpen = true)}>
    <Search size={14} />
    <span class="ph">Search agents, projects, actions…</span>
    <span class="kbd">⌘K</span>
  </button>
  <button class="btn primary new" onclick={onnew} title="New agent (N)">
    <Plus size={15} /><span class="lbl">New agent</span>
  </button>
</header>

<style>
  .hdr {
    display: flex;
    align-items: center;
    gap: 10px;
    height: var(--header-h);
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--border);
    flex: none;
  }
  .menu {
    display: none;
  }
  .crumbs {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: 1;
    min-width: 0;
    container-type: inline-size;
  }
  .lead {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    flex: none;
    height: 26px;
    padding: 0 6px;
    border-radius: var(--r-sm);
    color: var(--text-2);
  }
  .lead:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .lead .ico {
    position: relative;
    display: inline-flex;
  }
  .lead .state {
    position: absolute;
    top: -3px;
    right: -4px;
    display: inline-flex;
    pointer-events: none;
  }
  .lead .name {
    max-width: 150px;
    font-size: var(--fs-sm);
  }
  @container (max-width: 560px) {
    .lead .name {
      display: none;
    }
  }
  .crumbs :global(.sep) {
    flex: none;
    color: var(--text-3);
  }
  .crumb {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding: 3px 6px;
    border-radius: var(--r-sm);
  }
  .crumb.link {
    color: var(--text-2);
    flex-shrink: 1;
  }
  .crumb.link:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  /* A long title gives way before the host and the project do: with less, they lose a fraction of a pixel and end in "…". */
  .crumb.current {
    display: block;
    flex-shrink: 1000000;
    font-weight: 500;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 280px;
    height: 28px;
    padding: 0 6px 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg-1);
    color: var(--text-3);
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease);
  }
  .search:hover {
    border-color: var(--border-strong);
    color: var(--text-2);
  }
  .ph {
    flex: 1;
    text-align: left;
    font-size: var(--fs-sm);
  }
  @media (max-width: 1100px) {
    .search {
      width: auto;
    }
    .ph {
      display: none;
    }
  }
  @media (max-width: 860px) {
    .menu {
      display: inline-flex;
      margin-left: -6px;
    }
    .hdr {
      padding: 0 8px 0 12px;
      gap: 6px;
    }
    .search .kbd {
      display: none;
    }
    .search {
      border: 0;
      background: transparent;
      width: 28px;
      padding: 0;
      justify-content: center;
    }
    .new {
      width: 28px;
      padding: 0;
    }
    .lbl {
      display: none;
    }
    .crumb.link:not(.parent),
    .nested .crumb.current {
      display: none;
    }
    .lead {
      width: 44px;
      height: 44px;
      padding: 0;
    }
    .lead .name {
      display: none;
    }
    .crumb.parent {
      color: var(--text);
      font-weight: 500;
    }
    .crumbs :global(.sep) {
      display: none;
    }
  }
</style>
