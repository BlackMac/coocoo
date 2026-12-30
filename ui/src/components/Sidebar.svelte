<script lang="ts">
  import { tick, untrack } from 'svelte';
   import { fleet, key, splitKey } from '../lib/fleet.svelte';
  import { desktopUpdate } from '../lib/desktop-update.svelte';
   import { href, router } from '../lib/router.svelte';
  import { agentState, namedRole, STATE_RANK, unnamed, type AgentState } from '../lib/status';
  import { ui } from '../lib/ui.svelte';
  import type { AgentSummary, Project } from '../lib/protocol';
  import { ChevronRight, Download, Ellipsis, FolderGit2, LayoutDashboard, MessagesSquare, Moon, Newspaper, Plus, Search, Server, Sprout, Sun, Bot, Waypoints } from '../lib/icons';
  import { agentMenu, projectMenu, renameAgent, renameProject } from '../lib/menus';
  import StatusDot from './StatusDot.svelte';
  import HostDot from './HostDot.svelte';
  import Menu from './Menu.svelte';
  import PersonaAvatar from './PersonaAvatar.svelte';

  /** Desktop installers (deb, AppImage, dmg, nsis) built by .github/workflows/desktop-release.yml. */
  const DESKTOP_DOWNLOAD_URL = 'https://github.com/BlackMac/coocoo/releases/latest';

  /** Collapsed projects (by key) and sections (`section:<name>`). */
  const COLLAPSE_KEY = 'coocoo.collapsed';
  const PROJECTS_SECTION = 'section:projects';
  let collapsed = $state<Record<string, boolean>>(JSON.parse(localStorage.getItem(COLLAPSE_KEY) ?? '{}'));

  function toggle(k: string) {
    collapsed[k] = !collapsed[k];
    localStorage.setItem(COLLAPSE_KEY, JSON.stringify(collapsed));
  }

  const route = $derived(router.route);
  const activeAgent = $derived(route.name === 'agent' ? key(route.host, route.id) : null);
  const activeProject = $derived(route.name === 'project' ? key(route.host, route.id) : null);
  /** Row being renamed in place from its menu: `a:<key>` or `p:<key>`. */
  let renaming = $state<string | null>(null);

  function focusSelect(el: HTMLInputElement) {
    el.focus();
    el.select();
  }

  interface Group {
    hostId: string;
    name: string;
    online: boolean;
    projects: { p: Project; agents: AgentSummary[] }[];
    loose: AgentSummary[];
  }

  /** Shown in the tree: archived agents only while open. */
  const listed = (a: AgentSummary) => a.status !== 'stopped' || key(a.hostId, a.id) === activeAgent;

  const projectOf = (a: AgentSummary) => fleet.project(a.hostId, a.projectId);

  /** A removed project's coordinator has no project to be listed under: an ordinary row. */
  const isCoordinator = (a: AgentSummary) => a.role === 'coordinator' && !!projectOf(a);
  const isPinned = (a: AgentSummary) => !!a.pinnedAt && !isCoordinator(a);

  /** Every coordinator of the fleet, the Fleet Coordinator first, then by project name; they leave Pinned and their project's list.
   *  Read from `fleet.agents`: `agentList` follows the host filter, this section does not. */
  const coordinators = $derived(
    Object.values(fleet.agents)
      .filter((a) => isCoordinator(a) && listed(a))
      .map((a) => {
        const p = projectOf(a)!;
        return { a, p, name: p.persona?.name ?? p.name, host: fleet.hosts[a.hostId]?.name ?? a.hostId };
      })
      .sort((x, y) => Number(!!y.a.fleet) - Number(!!x.a.fleet) || x.name.localeCompare(y.name) || x.host.localeCompare(y.host)),
  );

  /** Pinned agents, oldest pin first; they leave their project's list. */
  const pinned = $derived(
    fleet.agentList.filter((a) => isPinned(a) && listed(a)).sort((a, b) => (a.pinnedAt ?? 0) - (b.pinnedAt ?? 0)),
  );

  const groups = $derived.by<Group[]>(() => {
    const out: Group[] = [];
    for (const h of fleet.hostList) {
      if (fleet.hostFilter && h.id !== fleet.hostFilter) continue;
      const agents = fleet.agentList.filter((a) => a.hostId === h.id && !isPinned(a) && !isCoordinator(a) && listed(a));
      const projects = fleet.projectList
        .filter((p) => p.hostId === h.id)
        .map((p) => ({ p, agents: agents.filter((a) => a.projectId === p.id) }));
      const loose = agents.filter((a) => !a.projectId || !fleet.projects[key(h.id, a.projectId)]);
      if (!projects.length && !loose.length && !h.online) continue;
      out.push({ hostId: h.id, name: h.name, online: h.online, projects, loose });
    }
    return out;
  });

  const projectsOpen = $derived(!collapsed[PROJECTS_SECTION]);
  let tree = $state<HTMLDivElement>();

  // "Open Project": the project's row comes into view, whatever hid it.
  $effect(() => {
    const r = ui.revealProject;
    if (!r) return;
    untrack(() => {
      const [host] = splitKey(r.key);
      if (fleet.hostFilter && fleet.hostFilter !== host) fleet.hostFilter = null;
      if (collapsed[PROJECTS_SECTION]) toggle(PROJECTS_SECTION);
    });
    void tick().then(() => tree?.querySelector(`[data-project="${CSS.escape(r.key)}"]`)?.scrollIntoView({ block: 'nearest' }));
  });

  /** Where a pinned agent belongs, shown after its title. */
  function pinContext(a: AgentSummary): string | undefined {
    const p = projectOf(a);
    return p ? (p.persona?.name ?? p.name) : undefined;
  }

  /** Most urgent state among a project's agents, for the collapsed summary dot. */
  function summaryState(agents: AgentSummary[]): AgentState | null {
    let best: AgentState | null = null;
    for (const a of agents) {
      const s = agentState(a);
      if (STATE_RANK[s] <= STATE_RANK.review && (best === null || STATE_RANK[s] < STATE_RANK[best])) best = s;
    }
    return best;
  }
</script>

{#snippet renameInput(value: string, label: string, save: (v: string) => void)}
  <input
    class="rename"
    {value}
    aria-label={label}
    use:focusSelect
    onblur={(e) => {
      if (renaming === null) return;
      renaming = null;
      const v = e.currentTarget.value.trim();
      if (v && v !== value) save(v);
    }}
    onkeydown={(e) => {
      if (e.key === 'Enter') e.currentTarget.blur();
      else if (e.key === 'Escape') {
        e.stopPropagation();
        renaming = null;
      }
    }}
  />
{/snippet}

{#snippet projectIcon(p: Project)}
  {@const icon = p.persona ? undefined : fleet.projectIcon(p)}
  {#if p.persona}<PersonaAvatar project={p} />{:else if icon}<img class="picon" src={icon} alt="" />{:else}<FolderGit2 size={14} />{/if}
{/snippet}

<!-- A coordinator is listed by its project; its own name, if it has one, and its host are small beside it. -->
{#snippet coordinatorRow(a: AgentSummary, p: Project, name: string, host: string)}
  {@const own = namedRole(a, p.name).role && !unnamed(a, p.name) ? a.title : undefined}
  <div class="row agent coordinator" class:active={activeAgent === key(a.hostId, a.id)} style:--depth={0}>
    <a class="alink" href={href({ name: 'agent', host: a.hostId, id: a.id })} title={`${own ? `${own} · ` : ''}${a.fleet ? `Fleet Coordinator · ${name}` : a.improver ? 'Improver' : `Coordinator of ${name}`} · ${host}`}>
      <span class="cicon">{@render projectIcon(p)}</span>
      <span class="cname ellipsis" class:unread={a.unread}>{name}</span>
      {#if a.fleet}
        <span class="fleet" class:two={fleet.fleetRoles.length > 1} title={fleet.fleetRoles.length > 1 ? 'There are two Fleet Coordinators: switch one off in its Config' : undefined}>Fleet</span>
      {/if}
      <span class="chost ellipsis">{own ? `${own} · ${host}` : host}</span>
      <span class="fill"></span>
      <StatusDot state={agentState(a)} size={7} agent={a} />
      {#if a.pendingRequests}<span class="badge sm">{a.pendingRequests}</span>{/if}
    </a>
    <span class="more">
      <Menu label="Coordinator actions" items={agentMenu(a)}>{#snippet trigger()}<Ellipsis size={14} />{/snippet}</Menu>
    </span>
  </div>
{/snippet}

{#snippet agentRow(a: AgentSummary, depth: number, context?: string)}
  {@const k = key(a.hostId, a.id)}
  <div class="row agent" class:active={activeAgent === k} style:--depth={depth}>
    {#if renaming === `a:${k}`}
      <StatusDot state={agentState(a)} size={7} agent={a} />
      {@render renameInput(a.title, 'Agent title', (title) => renameAgent(a, title))}
    {:else}
      <a class="alink" href={href({ name: 'agent', host: a.hostId, id: a.id })} title={[context ? `${a.title} · ${context}` : a.title, a.paused ? fleet.stateLabel(a) : fleet.waitLine(a)].filter(Boolean).join('\n')}>
        <StatusDot state={agentState(a)} size={7} agent={a} />
        <span class="ellipsis" class:unread={a.unread}>{a.title}</span>
        {#if context}<span class="ctx ellipsis">{context}</span>{/if}
        {#if a.pendingRequests}<span class="badge sm">{a.pendingRequests}</span>{/if}
      </a>
      <span class="more">
        <Menu label="Agent actions" items={agentMenu(a, () => (renaming = `a:${k}`))}>{#snippet trigger()}<Ellipsis size={14} />{/snippet}</Menu>
      </span>
    {/if}
  </div>
{/snippet}

{#snippet agentTree(agents: AgentSummary[], depth: number)}
  {@const ids = new Set(agents.map((a) => a.id))}
  {#each agents.filter((a) => !a.parentId || !ids.has(a.parentId)) as a (a.id)}
    {@render agentRow(a, depth)}
    {#each agents.filter((c) => c.parentId === a.id) as c (c.id)}
      {@render agentRow(c, depth + 1)}
    {/each}
  {/each}
{/snippet}

<aside class="sidebar">
  <div class="brand">
    <span class="logo" aria-hidden="true">
      <svg viewBox="0 0 32 32" width="22" height="22"><rect width="32" height="32" rx="8" fill="var(--accent)" /><circle cx="12.5" cy="16" r="5" fill="none" stroke="#fff" stroke-width="2.6" /><circle cx="20.5" cy="16" r="5" fill="none" stroke="#fff" stroke-width="2.6" opacity=".85" /></svg>
    </span>
    <span class="name">Coocoo</span>
     {#if !fleet.native}
       <a class="btn ghost icon sm dl" href={DESKTOP_DOWNLOAD_URL} target="_blank" rel="noopener noreferrer" title="Download the desktop app" aria-label="Download the desktop app">
         <Download size={14} />
       </a>
    {:else if desktopUpdate.availableVersion}
      <a class="btn ghost icon sm update-badge" href="#/settings" title={`Desktop update to v${desktopUpdate.availableVersion} available`} aria-label="Desktop update available">
        <Download size={14} />
        <span class="dot"></span>
      </a>
     {/if}
    <span class="conn" data-state={fleet.conn} title={`Daemon: ${fleet.conn}`}></span>
  </div>

  <div class="hosts" role="radiogroup" aria-label="Host filter">
    <button class="hchip" class:on={!fleet.hostFilter} role="radio" aria-checked={!fleet.hostFilter} onclick={() => (fleet.hostFilter = null)}>All hosts</button>
    {#each fleet.hostList as h (h.id)}
      <button
        class="hchip"
        class:on={fleet.hostFilter === h.id}
        role="radio"
        aria-checked={fleet.hostFilter === h.id}
        title={h.online ? h.name : `${h.name} — offline`}
        onclick={() => (fleet.hostFilter = fleet.hostFilter === h.id ? null : h.id)}
      >
        <HostDot online={h.online} />{h.name}
      </button>
    {/each}
  </div>

  <nav class="nav">
    <a class="row" class:active={route.name === 'overview'} href="#/">
      <LayoutDashboard size={15} />
      <span>Overview</span>
      {#if fleet.needsCount}<span class="badge" class:urgent={fleet.needsUrgent}>{fleet.needsCount}</span>{/if}
    </a>
    <a class="row" class:active={route.name === 'feed'} href="#/feed">
      <Newspaper size={15} />
      <span>Feed</span>
      {#if fleet.feedUnseen}<span class="badge" title="New posts and replies">{fleet.feedUnseen}</span>{/if}
    </a>
    <a class="row" class:active={route.name === 'swarm'} href="#/swarm">
      <Waypoints size={15} />
      <span>Swarm</span>
    </a>
    <a class="row" class:active={route.name === 'forum'} href="#/forum">
      <MessagesSquare size={15} />
      <span>Forum</span>
    </a>
    {#if fleet.improverShown}
      <a class="row" class:active={route.name === 'improver'} href="#/improver">
        <Sprout size={15} />
        <span>Improver</span>
        {#if fleet.improverUnseen}<span class="badge" title="New posts">{fleet.improverUnseen}</span>{/if}
      </a>
    {/if}
    <button class="row" onclick={() => (ui.paletteOpen = true)}>
      <Search size={15} />
      <span>Jump to…</span>
      <span class="kbd">⌘K</span>
    </button>
  </nav>

  <div class="tree" bind:this={tree}>
    {#if pinned.length}
      <div class="tree-head"><span>Pinned</span></div>
      {#each pinned as a (key(a.hostId, a.id))}
        {@render agentRow(a, 0, pinContext(a))}
      {/each}
    {/if}
    {#if coordinators.length}
      <div class="tree-head"><span>Coordinators</span></div>
      {#each coordinators as { a, p, name, host } (key(a.hostId, a.id))}
        {@render coordinatorRow(a, p, name, host)}
      {/each}
    {/if}
    <div class="tree-head">
      <button class="section" aria-expanded={projectsOpen} onclick={() => toggle(PROJECTS_SECTION)}>
        <span class="caret" class:open={projectsOpen} aria-hidden="true"><ChevronRight size={12} /></span>
        Projects
      </button>
      <button class="btn ghost icon sm" title="Add project" aria-label="Add project" onclick={() => (ui.dialog = { kind: 'addProject', hostId: fleet.hostFilter ?? undefined })}>
        <Plus size={14} />
      </button>
    </div>
    {#each projectsOpen ? groups : [] as g (g.hostId)}
      {#if fleet.hostList.length > 1 && !fleet.hostFilter}
        <div class="host-label"><HostDot online={g.online} size={5} />{g.name}</div>
      {/if}
      {#each g.projects as { p, agents } (p.id)}
        {@const k = key(p.hostId, p.id)}
        {@const open = !collapsed[k]}
        {@const sum = summaryState(agents)}
        <div class="project" data-project={k}>
          <div class="row prow" class:active={activeProject === k}>
            <button class="caret" class:open aria-label={open ? 'Collapse' : 'Expand'} aria-expanded={open} onclick={() => toggle(k)}>
              <ChevronRight size={13} />
            </button>
            {#if renaming === `p:${k}`}
              {@render projectIcon(p)}
              {@render renameInput(p.name, 'Project name', (name) => renameProject(p, name))}
            {:else}
              <a class="plink" href={href({ name: 'project', host: p.hostId, id: p.id })} title={p.persona ? `${p.persona.name} · project ${p.name}` : undefined}>
                {@render projectIcon(p)}
                <span class="ellipsis">{p.persona?.name ?? p.name}</span>
              </a>
              {#if !open && sum}<StatusDot state={sum} size={6} />{/if}
              {#if agents.length}<span class="cnt num">{agents.length}</span>{/if}
              <span class="more">
                <Menu label="Project actions" items={projectMenu(p, { rename: () => (renaming = `p:${k}`) })}>{#snippet trigger()}<Ellipsis size={14} />{/snippet}</Menu>
              </span>
            {/if}
          </div>
          {#if open}
            {@render agentTree(agents, 1)}
          {/if}
        </div>
      {/each}
      {#if g.loose.length}
        <div class="project">
          <div class="row prow loose">
            <span class="caret-pad"></span>
            <Bot size={14} />
            <span class="ellipsis">Other agents</span>
          </div>
          {@render agentTree(g.loose, 1)}
        </div>
      {/if}
      {#if !g.projects.length && !g.loose.length}
        <div class="none">{!g.online ? 'Offline' : fleet.hostLoaded(g.hostId) ? 'No projects yet' : 'Loading…'}</div>
      {/if}
    {/each}
  </div>

  <div class="foot">
     <a class="row" class:active={route.name === 'settings'} href="#/settings">
       <Server size={15} />
       <span>Hosts &amp; Settings</span>
      {#if fleet.native && desktopUpdate.availableVersion}
        <span class="badge update-badge-text">v{desktopUpdate.availableVersion}</span>
      {/if}
     </a>
    <button class="btn ghost icon" title="Toggle theme" aria-label="Toggle theme" onclick={() => ui.toggleTheme()}>
      {#if ui.theme === 'dark'}<Sun size={15} />{:else}<Moon size={15} />{/if}
    </button>
  </div>
</aside>

<style>
  .badge.urgent {
    background: var(--red-soft);
    color: var(--red);
  }
  .sidebar {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    border-right: 1px solid var(--border);
    background: var(--bg-1);
    user-select: none;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
    height: var(--header-h);
    padding: 0 14px;
    flex: none;
  }
  .logo {
    display: flex;
  }
  .name {
    font-weight: 600;
    font-size: 14px;
    letter-spacing: -0.01em;
  }
  .dl {
    margin-left: -4px;
  }
  .update-badge {
    position: relative;
    margin-left: -4px;
    color: var(--accent);
  }
  .update-badge .dot {
    position: absolute;
    top: 4px;
    right: 4px;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
  }
  .update-badge-text {
    background: var(--accent-subtle);
    color: var(--accent);
    font-weight: 600;
  }
  .conn {
    width: 6px;
    height: 6px;
    margin-left: auto;
    border-radius: 50%;
    background: var(--amber);
  }
  .conn[data-state='open'] {
    background: var(--green);
    opacity: 0.8;
  }
  .conn[data-state='closed'],
  .conn[data-state='unauthorized'] {
    background: var(--red);
  }

  .hosts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 2px 10px 10px;
    flex: none;
  }
  .hchip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 99px;
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 500;
    cursor: pointer;
    transition:
      background var(--t-fast) var(--ease),
      color var(--t-fast) var(--ease);
  }
  .hchip:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  .hchip.on {
    background: var(--bg-active);
    border-color: var(--border-strong);
    color: var(--text);
  }

  .nav,
  .foot {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 0 8px;
    flex: none;
  }
  .foot {
    flex-direction: row;
    align-items: center;
    gap: 4px;
    padding: 8px;
    border-top: 1px solid var(--border);
  }
  .foot .row {
    flex: 1;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--r);
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs);
    text-align: left;
    cursor: pointer;
    min-width: 0;
    width: 100%;
  }
  .row:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .row.active {
    background: var(--bg-active);
    color: var(--text);
  }
  .row > span:not(.badge):not(.kbd):not(.cnt):not(.more):not(.caret-pad) {
    flex: 1;
    min-width: 0;
  }
  .row .kbd {
    margin-left: auto;
  }

  .tree {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 6px 8px 12px;
  }
  .tree-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 30px;
    padding: 0 2px 0 8px;
    margin-top: 6px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .host-label {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 10px 8px 4px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    font-weight: 500;
  }
  .prow {
    gap: 4px;
    padding-left: 2px;
    cursor: default;
  }
  /* "Other agents" lines up with the project rows: icon under icon, name under name. */
  .prow.loose {
    color: var(--text-3);
  }
  .prow.loose > .ellipsis {
    margin-left: 3px;
  }
  .caret,
  .caret-pad {
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    flex: none;
    padding: 0;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .caret :global(svg) {
    transition: transform var(--t-fast) var(--ease);
  }
  .caret.open :global(svg) {
    transform: rotate(90deg);
  }
  .caret:hover {
    color: var(--text);
  }
  .picon {
    width: 14px;
    height: 14px;
    flex: none;
    object-fit: contain;
    border-radius: 3px;
  }
  /* A long project name shortens, its icon does not. */
  .plink > :global(svg) {
    flex: none;
  }
  .plink,
  .alink {
    display: flex;
    align-items: center;
    gap: 7px;
    flex: 1;
    min-width: 0;
    height: 100%;
    color: inherit;
  }
  .alink {
    gap: 8px;
  }
  .alink > .ellipsis {
    flex: 1;
  }
  .cicon {
    display: flex;
    flex: none;
    color: var(--violet);
  }
  /* The project name gives way last: the host shrinks (and goes) first. */
  .coordinator .alink > .cname {
    flex: 0 1 auto;
  }
  .coordinator .alink > .chost {
    flex: 0 1000 auto;
    min-width: 0;
    margin-left: -3px;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .fleet {
    flex: none;
    padding: 0 6px;
    border-radius: 99px;
    background: var(--violet-soft);
    color: var(--violet);
    font-size: var(--fs-xs);
    font-weight: 600;
    line-height: 16px;
  }
  .fleet.two {
    background: var(--amber-soft);
    color: var(--amber);
  }
  .coordinator .fill {
    flex: 1 0 0;
    margin-left: -8px;
  }
  .tree-head .section {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 100%;
    margin-left: -6px;
    padding: 0 4px 0 2px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    letter-spacing: inherit;
    text-transform: inherit;
    cursor: pointer;
  }
  .tree-head .section:hover {
    color: var(--text);
  }
  .tree-head .caret {
    width: 14px;
    height: 14px;
  }
  /* The "…" menu shows on hover (always on touch screens) and while open; on hover it takes the
     place of the agent count. */
  .more {
    display: none;
    flex: none;
    margin-right: -5px;
  }
  .more :global(.btn) {
    width: 20px;
    height: 20px;
  }
  .row:is(:hover, :focus-within) .more,
  .more:has(:global([aria-expanded='true'])) {
    display: block;
  }
  @media (hover: hover) {
    .row:is(:hover, :focus-within):has(.more) .cnt {
      display: none;
    }
  }
  @media (hover: none) {
    .more {
      display: block;
    }
  }
  .rename {
    user-select: text;
    flex: 1;
    min-width: 0;
    height: 22px;
    margin-left: 3px;
    padding: 0 5px;
    border: 1px solid var(--accent);
    border-radius: var(--r-sm);
    outline: none;
    box-shadow: 0 0 0 2px var(--accent-soft);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  .cnt {
    color: var(--text-3);
    font-size: var(--fs-xs);
    padding-right: 2px;
  }
  .agent {
    height: 26px;
    padding-left: calc(10px + var(--depth) * 14px);
    font-size: var(--fs-sm);
  }
  .agent .unread {
    color: var(--text);
    font-weight: 500;
  }
  .agent .ctx {
    flex: 0 1 auto;
    max-width: 45%;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .badge.sm {
    min-width: 16px;
    height: 16px;
    font-size: 10px;
  }
  .none {
    padding: 4px 10px 6px 28px;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
</style>
