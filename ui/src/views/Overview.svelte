<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { agentState, GROUPS } from '../lib/status';
  import { ui } from '../lib/ui.svelte';
  import { Plus, FolderGit2, ChevronDown } from '../lib/icons';
  import HostCard from '../components/HostCard.svelte';
  import AgentRow from '../components/AgentRow.svelte';
  import NeedsYou from '../components/NeedsYou.svelte';
  import ProjectCard from '../components/ProjectCard.svelte';
  import ViewTabs from '../insights/ViewTabs.svelte';

  $effect(() => fleet.watchStats());

  const hosts = $derived(fleet.hostList.filter((h) => !fleet.hostFilter || h.id === fleet.hostFilter));
  const groups = $derived(
    GROUPS.map((g) => ({ ...g, agents: fleet.agentList.filter((a) => g.states.includes(agentState(a))) })).filter((g) => g.agents.length),
  );
  const working = $derived(fleet.agentList.filter((a) => agentState(a) === 'working').length);

  let folded = $state<Record<string, boolean>>({ hibernated: true });
</script>

<div class="scroll">
  <div class="page">
    <div class="titlebar">
      <ViewTabs current="overview" />
      <div class="summary num">
        <span><i class="d working"></i>{working} working</span>
      </div>
    </div>

    <NeedsYou />

    <section class="hosts" aria-label="Hosts">
      {#each hosts as h (h.id)}<HostCard host={h} />{/each}
    </section>

    <section aria-label="Agents" class="agents-sec">
      <h2 class="section-title">Agents <span class="count">{fleet.agentList.length}</span></h2>
      {#if groups.length}
        <div class="groups card">
          {#each groups as g (g.id)}
            <div class="group">
              <button class="ghead" onclick={() => (folded[g.id] = !folded[g.id])} aria-expanded={!folded[g.id]}>
                <span class="caret" class:open={!folded[g.id]}><ChevronDown size={13} /></span>
                <span class="gl" data-g={g.id}>{g.label}</span>
                <span class="count num">{g.agents.length}</span>
              </button>
              {#if !folded[g.id]}
                <div class="rows">
                  {#each g.agents as a (`${a.hostId}:${a.id}`)}<AgentRow agent={a} />{/each}
                </div>
              {/if}
            </div>
          {/each}
        </div>
      {:else}
        <div class="card empty">
          <strong>No agents yet</strong>
          <span>Start one on any project — locally or on a remote host.</span>
          <button class="btn primary" onclick={() => (ui.dialog = { kind: 'newAgent', hostId: fleet.hostFilter ?? undefined })}><Plus size={14} /> New agent</button>
        </div>
      {/if}
    </section>

    <section aria-label="Projects">
      <h2 class="section-title">
        Projects <span class="count">{fleet.projectList.length}</span>
        <button class="btn ghost sm add" onclick={() => (ui.dialog = { kind: 'addProject', hostId: fleet.hostFilter ?? undefined })}><Plus size={13} /> Add project</button>
      </h2>
      {#if fleet.projectList.length}
        <div class="pgrid">
          {#each fleet.projectList as p (`${p.hostId}:${p.id}`)}<ProjectCard project={p} />{/each}
        </div>
      {:else}
        <div class="card empty">
          <FolderGit2 size={20} />
          <strong>No projects</strong>
          <span>Add a directory on any host to start agents in it.</span>
        </div>
      {/if}
    </section>
  </div>
</div>

<style>
  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .page {
    max-width: 1280px;
    margin: 0 auto;
    padding: 20px 24px 48px;
    display: flex;
    flex-direction: column;
    gap: 26px;
  }
  .titlebar {
    display: flex;
    align-items: baseline;
    gap: 16px;
    flex-wrap: wrap;
  }
  .summary {
    display: flex;
    gap: 14px;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .summary span {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .d {
    width: 7px;
    height: 7px;
    border-radius: 50%;
  }
  .d.working {
    background: var(--blue);
  }
  .hosts {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 10px;
  }

  .agents-sec {
    container-type: inline-size;
  }
  .groups {
    padding: 4px;
  }
  .group + .group {
    margin-top: 2px;
    border-top: 1px solid var(--border);
    padding-top: 2px;
  }
  .ghead {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    height: 30px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    cursor: pointer;
  }
  .ghead:hover {
    color: var(--text);
  }
  .caret {
    display: flex;
    transform: rotate(-90deg);
    transition: transform var(--t-fast) var(--ease);
    color: var(--text-3);
  }
  .caret.open {
    transform: none;
  }
  .gl[data-g='needs'] {
    color: var(--amber);
  }
  .gl[data-g='working'] {
    color: var(--blue);
  }
  .gl[data-g='review'] {
    color: var(--green);
  }
  .ghead .count {
    color: var(--text-3);
    font-weight: 500;
  }
  .rows {
    padding-bottom: 4px;
  }

  .add {
    margin-left: auto;
    font-weight: 500;
  }
  .pgrid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
    gap: 10px;
  }

  @media (max-width: 640px) {
    .hosts {
      display: flex;
      overflow-x: auto;
      scroll-snap-type: x mandatory;
      margin: 0 -12px;
      padding: 0 12px 2px;
      scrollbar-width: none;
    }
    .hosts > :global(*) {
      flex: 0 0 82%;
      scroll-snap-align: center;
    }
    .page {
      padding: 16px 12px 40px;
      gap: 22px;
    }
  }
</style>
