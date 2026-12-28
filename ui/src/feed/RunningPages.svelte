<script lang="ts">
  import { untrack } from 'svelte';
  import { now } from '../lib/clock.svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { ago } from '../lib/format';
  import { copy, type MenuItem } from '../lib/menus';
  import { Ban, Bot, ChevronRight, Copy, Ellipsis, Globe, Monitor, Wifi } from '../lib/icons';
  import type { AgentSummary, RunningPage } from '../lib/protocol';
  import { router } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import Menu from '../components/Menu.svelte';
  import { address, opens, ownHost, reachText, stopMessage } from './pages';
  import ProjectMark from './ProjectMark.svelte';

  // What runs right now and can be looked at in a browser: what agents put there, and folded up
  // below it what belongs to a project and is always on. Names are an agent's or a page's: text only.
  let { pages }: { pages: RunningPage[] } = $props();

  const own = $derived(ownHost(fleet.homeId, fleet.native, location.hostname));
  const previews = $derived(pages.filter((p) => p.kind === 'preview'));
  const apps = $derived(pages.filter((p) => p.kind === 'app').sort((a, b) => a.name.localeCompare(b.name)));
  /** Beside the posts the list leaves room for what is below it; what asks something stays. */
  const later = $derived(new Set(previews.filter((p, i) => i >= 4 && !p.forgotten)));
  let all = $state(false);
  const REACH = { host: Monitor, home: Wifi, anywhere: Globe };

  const hostOf = (p: RunningPage) => fleet.host(p.hostId)?.name ?? p.hostId;
  const projectOf = (p: RunningPage) => fleet.project(p.hostId, p.projectId);
  const nameOf = (p: RunningPage) => projectOf(p)?.name ?? p.projectName;
  const agentOf = (p: RunningPage) => (p.agent ? fleet.agent(p.hostId, p.agent.id) : undefined);

  /** By page; again when a new one was taken. They stay on the host that took them. */
  let pictures = $state<Record<string, { at: number; src?: string }>>({});
  $effect(() => {
    const wanted = previews.flatMap((p) => (p.picture ? [{ k: key(p.hostId, p.id), at: p.picture, id: p.id, host: p.hostId }] : []));
    untrack(() => {
      for (const { k, at, id, host } of wanted) {
        if (pictures[k]?.at === at) continue;
        pictures[k] = { at, src: pictures[k]?.src };
        fleet.call('pages.image', { id }, host).then(
          ({ mime, data }) => (pictures[k] = { at, src: `data:${mime};base64,${data}` }),
          () => {},
        );
      }
    });
  });

  /** Who can stop it: its agent, else the coordinator of its project. */
  function stopper(p: RunningPage): AgentSummary | undefined {
    const agent = agentOf(p);
    if (agent && agent.status !== 'stopped') return agent;
    const lead = fleet.coordinator(p.hostId, p.projectId);
    return lead?.enabled && lead.agentId ? fleet.agent(p.hostId, lead.agentId) : undefined;
  }

  let asked = $state<Record<string, boolean>>({});

  async function askToStop(p: RunningPage, agent: AgentSummary) {
    const k = key(p.hostId, p.id);
    asked[k] = true;
    try {
      const busy = ['starting', 'running', 'waiting'].includes(agent.status);
      await fleet.call('agents.prompt', { id: agent.id, message: stopMessage(p), mode: busy ? 'followUp' : 'auto' }, agent.hostId, 60_000);
      ui.toast('success', `Asked ${fleet.nameOf(agent)}`, busy ? 'It reads this when it is done with what it does now.' : undefined, {
        label: 'Open chat',
        run: () => openAgent(agent),
      });
    } catch (err) {
      delete asked[k];
      ui.error('Could not ask the agent', err);
    }
  }

  async function keep(p: RunningPage) {
    try {
      await fleet.call('pages.keep', { id: p.id }, p.hostId);
    } catch (err) {
      ui.error('Could not keep it', err);
    }
  }

  const openAgent = (a: AgentSummary) => router.go({ name: 'agent', host: a.hostId, id: a.id });

  function menu(p: RunningPage): MenuItem[] {
    const [agent, who] = [agentOf(p), stopper(p)];
    return [
      { label: 'Copy address', icon: Copy, run: () => copy(p.url) },
      ...(agent ? [{ label: 'Open its agent', icon: Bot, run: () => openAgent(agent) }] : []),
      ...(who ? [{ label: who === agent ? 'Ask its agent to stop it' : 'Ask the coordinator to stop it', icon: Ban, disabled: asked[key(p.hostId, p.id)], run: () => void askToStop(p, who) }] : []),
    ];
  }
</script>

{#if previews.length}
  <ul class:all>
    {#each previews as p (key(p.hostId, p.id))}
      {@const Reach = REACH[p.reach]}
      {@const src = pictures[key(p.hostId, p.id)]?.src}
      {@const there = opens(p, own)}
      {@const who = stopper(p)}
      <li class:later={later.has(p)}>
        <div class="row" class:off={!there}>
          <span class="pic">{#if src}<img {src} alt="" />{:else}<ProjectMark project={projectOf(p)} size={26} />{/if}</span>
          <div class="what">
            <b>{p.name}</b>
            <span class="meta" title={p.agent && `Agent: ${p.agent.title}`}><ProjectMark project={projectOf(p)} size={13} /><span class="cut">{nameOf(p)} · {hostOf(p)} · {ago(p.since, now.value)}</span></span>
            <div class="foot">
              <span class="meta" title={address(p)}><Reach size={12} /><span class="cut">{reachText(p, own, hostOf(p))}</span></span>
              {#if there}<a class="btn sm" href={p.url} title={address(p)} aria-label="Open {p.name}" target="_blank" rel="noopener noreferrer">Open</a>{/if}
              <Menu items={menu(p)} label="More about {p.name}">{#snippet trigger()}<Ellipsis size={15} />{/snippet}</Menu>
            </div>
          </div>
        </div>
        {#if p.forgotten && !asked[key(p.hostId, p.id)]}
          <div class="forgotten">
            <span>Its agent is finished. Still needed?</span>
            <button class="btn sm" type="button" onclick={() => keep(p)}>Keep</button>
            {#if who}<button class="btn sm" type="button" onclick={() => askToStop(p, who)}>Ask to stop it</button>{/if}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
  {#if later.size && !all}<button class="btn sm more" type="button" onclick={() => (all = true)}>Show {later.size} more</button>{/if}
{:else}
  <p class="faint">Nothing to look at right now. Previews and test pages of your agents stand here while they run.</p>
{/if}
{#if apps.length}
  <details>
    <summary><ChevronRight size={14} />Always on <span class="faint">{apps.length}</span></summary>
    {#each apps as p (key(p.hostId, p.id))}
      {@const there = opens(p, own)}
      <a class="app" class:off={!there} href={there ? p.url : undefined} title={address(p)} target="_blank" rel="noopener noreferrer">
        <ProjectMark project={projectOf(p)} size={18} /><span class="name">{p.name}</span><span class="faint">{there ? hostOf(p) : reachText(p, own, hostOf(p))}</span>
      </a>
    {/each}
  </details>
{/if}

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  p {
    margin: 0;
  }
  li {
    padding: 10px 0;
  }
  li:first-child {
    padding-top: 0;
  }
  li:last-child {
    padding-bottom: 0;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  @container (min-width: 861px) {
    ul:not(.all) .later {
      display: none;
    }
  }
  .more {
    margin-top: 10px;
  }
  @container (max-width: 860px) {
    .more {
      display: none;
    }
  }
  .row {
    display: flex;
    gap: 11px;
  }
  .pic {
    display: grid;
    flex: none;
    width: 84px;
    height: 66px;
    place-items: center;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg-3);
    color: var(--text-3);
  }
  .pic > img {
    width: 100%;
    height: 100%;
    /* A grid item is at least as high as its picture. */
    min-height: 0;
    object-fit: cover;
    object-position: top;
  }
  .off .pic {
    opacity: 0.45;
  }
  .what {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    line-height: 1.3;
  }
  b {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .meta :global(svg) {
    flex: none;
  }
  .cut {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .foot {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-top: auto;
  }
  .foot .meta {
    flex: 1;
  }
  .forgotten {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 8px;
    padding: 7px 8px 7px 11px;
    border-radius: var(--r);
    background: var(--amber-soft);
    font-size: var(--fs-sm);
  }
  .forgotten span {
    flex: 1;
  }
  details {
    margin-top: 10px;
    border-top: 1px solid var(--border);
  }
  summary {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 12px 0 4px;
    font-weight: 600;
    list-style: none;
    cursor: pointer;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  [open] > summary :global(svg) {
    rotate: 90deg;
  }
  .app {
    display: flex;
    align-items: center;
    gap: 9px;
    min-height: 34px;
  }
  .app .name {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .app[href]:hover .name {
    text-decoration: underline;
  }
  .app.off .name {
    color: var(--text-3);
  }
  .app .faint {
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    .pic {
      width: 112px;
      height: 80px;
    }
    .app {
      min-height: 44px;
    }
  }
</style>
