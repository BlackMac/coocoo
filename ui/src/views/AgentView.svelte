<script lang="ts" module>
  // Heavy panels load on first use and stay cached for the session.
  let changesMod: Promise<typeof import('../panels/ChangesPanel.svelte')> | undefined;
  let browserMod: Promise<typeof import('../panels/BrowserPanel.svelte')> | undefined;
  let terminalMod: Promise<typeof import('../panels/TerminalPanel.svelte')> | undefined;
  let imagesMod: Promise<typeof import('../panels/ImagesPanel.svelte')> | undefined;
  let filesMod: Promise<typeof import('../panels/FilesPanel.svelte')> | undefined;
</script>

<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { cost, modelName } from '../lib/format';
  import { billing } from '../lib/billing';
  import { router } from '../lib/router.svelte';
  import { agentState, namedRole } from '../lib/status';
  import { ui, type PanelTab } from '../lib/ui.svelte';
  import { track } from '../lib/track';
  import { errorInTimeline, parseError } from '../lib/providerError';
  import { Ellipsis, FileDiff, FolderOpen, Globe, Image, Info, ListChecks, PanelRight, SquareKanban, Terminal, MessageSquareText, Network, Users } from '../lib/icons';
  import StatusDot from '../components/StatusDot.svelte';
  import WaitText from '../components/WaitText.svelte';
  import DelegationChip from '../components/DelegationChip.svelte';
  import InlineEdit from '../components/InlineEdit.svelte';
  import Menu from '../components/Menu.svelte';
  import { agentMenu, deleteAgent, renameAgent } from '../lib/menus';
  import Transcript from '../agent/Transcript.svelte';
  import Composer from '../agent/Composer.svelte';
  import DropHint from '../components/DropHint.svelte';
  import { fileDrop } from '../lib/drop';
  import NextCard from '../agent/NextCard.svelte';
  import PauseBar from '../agent/PauseBar.svelte';
  import RefusalBar from '../agent/RefusalBar.svelte';
  import GitBar from '../agent/GitBar.svelte';
  import GitChip from '../components/GitChip.svelte';
  import ActionsButton from '../components/ActionsButton.svelte';
  import { agentGit } from '../lib/git.svelte';
  import RequestCard from '../components/RequestCard.svelte';
  import PlanPanel from '../panels/PlanPanel.svelte';
  import InfoPanel from '../panels/InfoPanel.svelte';
  import BoardPanel from '../panels/BoardPanel.svelte';
  import SubagentsPanel from '../panels/SubagentsPanel.svelte';

  let { host, id }: { host: string; id: string } = $props();

  const k = $derived(key(host, id));
  const a = $derived(fleet.agents[k]);
  const st = $derived(a ? agentState(a) : 'idle');
  const timeline = $derived(fleet.timeline(host, id));
  const detail = $derived(fleet.details[k]);
  const requests = $derived(fleet.requests[k] ?? []);
  const project = $derived(a ? fleet.project(host, a.projectId) : undefined);
  const todoCount = $derived(a?.projectId ? (fleet.boards[key(host, a.projectId)]?.cards.filter((c) => c.column === 'todo').length ?? 0) : 0);
  const git = $derived(a ? agentGit(a, project, Object.values(fleet.agents)) : undefined);
  /** Whether the cost figure is money: the composer's quota meter loads the provider's usage. */
  const provider = $derived(a?.model?.includes('/') ? a.model.slice(0, a.model.indexOf('/')) : undefined);
  const billed = $derived(billing(provider, provider && a?.model ? fleet.usage[key(host, a.model)] : undefined));

  $effect(() => {
    void fleet.loadDetail(host, id);
  });

  // A field in a request card that gets focus (and the keyboard sliding in afterwards, which
  // shrinks the cards' box) is scrolled into view inside the cards.
  let reqsBox = $state<HTMLDivElement>();
  function revealField() {
    const el = document.activeElement;
    if (el instanceof HTMLElement && reqsBox?.contains(el)) el.scrollIntoView({ block: 'nearest' });
  }
  $effect(() => {
    const vv = window.visualViewport;
    if (!vv || !reqsBox) return;
    // After main.ts has applied the new `--app-height`.
    const onresize = () => requestAnimationFrame(revealField);
    vv.addEventListener('resize', onresize);
    return () => vv.removeEventListener('resize', onresize);
  });

  // Opening the agent (or it finishing while open and visible) marks it read.
  $effect(() => {
    if (a?.unread && document.visibilityState === 'visible') {
      fleet.call('agents.markRead', { id }, host).catch(() => {});
    }
  });

  const TABS: { id: PanelTab; label: string; icon: typeof FileDiff }[] = [
    { id: 'changes', label: 'Changes', icon: FileDiff },
    { id: 'files', label: 'Files', icon: FolderOpen },
    { id: 'browser', label: 'Browser', icon: Globe },
    { id: 'terminal', label: 'Terminal', icon: Terminal },
    { id: 'images', label: 'Images', icon: Image },
    { id: 'subagents', label: 'Subagents', icon: Users },
    { id: 'board', label: 'Board', icon: SquareKanban },
    { id: 'plan', label: 'Plan', icon: ListChecks },
    { id: 'info', label: 'Info', icon: Info },
  ];
  /** Coocoo agents this one started or handed work to that are working right now: they count in the Subagents badge. */
  const childrenWorking = $derived(a ? fleet.delegatesOf(host, id).filter((c) => c.status === 'running' || c.status === 'starting').length : 0);
  /** The role beside the title; an Improver without a name of its own is called by it already. */
  const role = $derived(a ? (namedRole(a, project?.name).role ?? (a.fleet ? 'Fleet' : a.improver ? 'Improver' : undefined)) : undefined);
  /** Agents working for this one (it is owed their reports); the Subagents tab lists them. */
  const delegated = $derived(a ? fleet.delegation(a) : undefined);
  /** The board belongs to the project: agents without one have none. */
  const tabs = $derived(a?.projectId ? TABS : TABS.filter((t) => t.id !== 'board'));

  const loadChanges = () => (changesMod ??= import('../panels/ChangesPanel.svelte'));
  const loadBrowser = () => (browserMod ??= import('../panels/BrowserPanel.svelte'));
  const loadTerminal = () => (terminalMod ??= import('../panels/TerminalPanel.svelte'));
  const loadImages = () => (imagesMod ??= import('../panels/ImagesPanel.svelte'));
  const loadFiles = () => (filesMod ??= import('../panels/FilesPanel.svelte'));
  const by = $derived({ agentId: id, projectId: a?.projectId ?? undefined });

  function togglePanel() {
    ui.panel.open = !ui.panel.open;
    if (ui.panel.open) track('panel', { ...by, meta: { panel: ui.panel.tab } });
  }

  // A picture the agent produces (a screenshot, an image it looks at, refinement mocks) is shown
  // in the Images tab right away, unless the user is typing in the side panel (a terminal) or
  // watching its subagents (whose pictures would pull them away). Phones keep the pane they show.
  let panelEl = $state<HTMLElement>();
  let arrived = fleet.imageArrived?.n ?? 0;
  $effect(() => {
    const x = fleet.imageArrived;
    if (!x || x.n <= arrived) return;
    arrived = x.n;
    if (x.key !== k) return;
    untrack(() => {
      ui.imageFocus = { agent: k, name: x.name, n: x.n };
      if (matchMedia('(max-width: 860px)').matches) return;
      const el = document.activeElement;
      if (el instanceof HTMLElement && panelEl?.contains(el) && (el.isContentEditable || el.matches('input, textarea, select'))) return;
      if (ui.panel.open && ui.panel.tab === 'subagents') return;
      ui.panel.tab = 'images';
      ui.panel.open = true;
    });
  });

  // The whole chat takes files for the next message.
  let composer = $state<Composer>();
  let filesOver = $state(false);

  // ─── Resizable panel ───────────────────────────────────────────────────────────────────────
  let dragging = $state(false);
  function startResize(e: PointerEvent) {
    const startX = e.clientX;
    const startW = ui.panel.width;
    dragging = true;
    const move = (ev: PointerEvent) => {
      ui.panel.width = Math.max(340, Math.min(window.innerWidth - 480, startW + (startX - ev.clientX)));
    };
    const up = () => {
      dragging = false;
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  }
</script>

{#if !a && fleet.host(host)?.online && !fleet.hostLoaded(host)}
  <div class="empty"><span class="spinner"></span><span>Waiting for {fleet.host(host)?.name}…</span></div>
{:else if !a}
  <div class="empty"><strong>Agent not found</strong><span>It may have been deleted, or its host is offline.</span></div>
{:else}
  <div class="agent" class:resizing={dragging} class:panel-open={ui.panel.open} style:--panel-w="{ui.panel.width}px" data-mobile={ui.mobilePane}>
    <section class="chat" {@attach fileDrop({ over: (at) => (filesOver = !!at), drop: (files) => composer?.take(files) })}>
      <header class="ahead">
        <div class="main">
          <div class="who">
            <StatusDot state={st} agent={a} />
            <h1><InlineEdit value={fleet.nameOf(a)} label="Agent title" onsave={(title) => renameAgent(a, title)} /></h1>
          </div>
          <div class="chips">
            {#if a.wait && st === 'working'}
              <span class="state waits" data-state={st} title={fleet.waitLine(a)}><WaitText wait={a.wait} {host} /></span>
            {:else}
              <span class="state" data-state={st}>{fleet.stateLabel(a)}</span>
            {/if}
            {#if role && a.projectId}
              {@const two = a.fleet && fleet.fleetRoles.length > 1}
              <button
                class="chip fleet"
                class:two
                aria-label={role}
                title={two
                  ? 'There are two Fleet Coordinators: switch one off'
                  : a.fleet
                    ? 'Fleet Coordinator: leads the coordinators of all projects on this and the linked hosts · settings'
                    : a.improver
                      ? 'Improver: measures how the agents on this and the linked hosts work and gets small things improved · settings'
                      : `Coordinator of ${project?.name ?? 'its project'} · settings`}
                onclick={() => (ui.dialog = { kind: 'coordinator', hostId: host, projectId: a.projectId! })}><Network size={12} /><span class="lbl">{role}</span></button
              >
            {/if}
            {#if delegated}<DelegationChip d={delegated} onclick={() => ui.showPanel('subagents', by)} />{/if}
            {#if git}<GitChip agent={a} {git} oncleanup={() => deleteAgent(a, true, true)} />{/if}
          </div>
        </div>
        <span class="meta num">
          <span title={a.model}>{modelName(a.model)}</span>
          {#if a.thinking}<span class="faint">· {a.thinking}</span>{/if}
          {#if a.contextPercent != null}<span class="sep">·</span><span class:hot={a.contextPercent >= 80}>{Math.round(a.contextPercent)}% ctx</span>{/if}
          <span class="sep">·</span>{#if a.costUsd != null}<span class="cost" class:plan={billed.subscription} title={billed.title}
              >{billed.subscription ? '≈' : ''}{cost(a.costUsd)}{#if billed.subscription}<span class="faint">{' '}in plan</span>{/if}</span
            >{:else}<span>{cost(a.costUsd)}</span>{/if}
        </span>
        <div class="hacts">
          {#if project}<ActionsButton {project} agent={a} />{/if}
          <Menu label="Agent actions" items={agentMenu(a)}>{#snippet trigger()}<Ellipsis size={15} />{/snippet}</Menu>
          <button class="btn ghost icon sm toggle" class:active={ui.panel.open} title="Toggle side panel" aria-label="Toggle side panel" onclick={togglePanel}>
            <PanelRight size={15} />
          </button>
        </div>
      </header>
      <nav class="mtabs" aria-label="Agent panes">
        <button class:on={ui.mobilePane === 'chat'} onclick={() => (ui.mobilePane = 'chat')}><MessageSquareText size={14} />Chat</button>
        {#each tabs as t (t.id)}
          <button class:on={ui.mobilePane === t.id} onclick={() => ui.showPanel(t.id, by)}><t.icon size={14} />{t.label}</button>
        {/each}
      </nav>
      {#if a.error && st === 'error' && !a.refused && !errorInTimeline(a.error, timeline.items)}
        <div class="errbar" title={a.error}>{parseError(a.error).title}</div>
      {/if}
      <Transcript {timeline} agent={a} at={router.route.name === 'agent' ? router.route.at : undefined} />
      <div class="bottom">
        {#if requests.length}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div class="reqs" bind:this={reqsBox} onfocusin={revealField}>{#each requests as r (r.id)}<RequestCard request={r} {host} />{/each}</div>
        {/if}
        {#if git}<GitBar agent={a} {git} />{/if}
        <PauseBar agent={a} onmodel={() => (ui.modelPicker = key(host, id))} />
        <RefusalBar agent={a} onmodel={() => (ui.modelPicker = key(host, id))} />
        <NextCard agent={a} />
        <Composer bind:this={composer} agent={a} {detail} />
      </div>
      {#if filesOver && a.status !== 'stopped'}<DropHint>Drop files to attach them to your message</DropHint>{/if}
    </section>

    {#if ui.panel.open}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="resizer" onpointerdown={startResize} title="Drag to resize"></div>
      <aside class="panel" bind:this={panelEl}>
        <div class="tabs" class:narrow={ui.panel.width < 620} role="tablist">
          {#each tabs as t (t.id)}
            <button role="tab" class:on={ui.panel.tab === t.id} aria-selected={ui.panel.tab === t.id} title={t.label} onclick={() => ui.showPanel(t.id, by)}>
              <t.icon size={14} /><span class="lbl">{t.label}</span>
              {#if t.id === 'changes' && a.diff?.files}<span class="cnt num">{a.diff.files}</span>{/if}
              {#if t.id === 'plan' && a.todos?.total}<span class="cnt num">{a.todos.done}/{a.todos.total}</span>{/if}
              {#if t.id === 'board' && todoCount}<span class="cnt num">{todoCount}</span>{/if}
              {#if t.id === 'subagents' && a.subagents + childrenWorking}<span class="cnt num run" title="{a.subagents + childrenWorking} running">{a.subagents + childrenWorking}</span>{/if}
            </button>
          {/each}
        </div>
        <div class="pbody">
          {#if ui.panel.tab === 'changes'}
            {#await loadChanges() then m}<m.default agent={a} {project} />{/await}
          {:else if ui.panel.tab === 'files'}
            {#await loadFiles() then m}<m.default agent={a} />{/await}
          {:else if ui.panel.tab === 'browser'}
            {#await loadBrowser() then m}<m.default agent={a} {project} />{/await}
          {:else if ui.panel.tab === 'terminal'}
            {#await loadTerminal() then m}<m.default {host} cwd={a.cwd} browserProfile={a.projectId ?? 'default'} />{/await}
          {:else if ui.panel.tab === 'images'}
            {#await loadImages() then m}<m.default agent={a} />{/await}
          {:else if ui.panel.tab === 'subagents'}
            <SubagentsPanel agent={a} />
          {:else if ui.panel.tab === 'board' && a.projectId}
            <BoardPanel {host} projectId={a.projectId} agent={a} />
          {:else if ui.panel.tab === 'plan'}
            <PlanPanel {detail} agent={a} />
          {:else}
            <InfoPanel agent={a} {detail} {project} />
          {/if}
        </div>
      </aside>
    {/if}
  </div>
{/if}

<style>
  .chip.fleet {
    flex: none;
    border-color: color-mix(in srgb, var(--violet) 35%, transparent);
    background: var(--violet-soft);
    color: var(--violet);
    cursor: pointer;
  }
  .chip.fleet.two {
    border-color: color-mix(in srgb, var(--amber) 35%, transparent);
    background: var(--amber-soft);
    color: var(--amber);
  }
  .agent {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  .agent.panel-open {
    grid-template-columns: minmax(380px, 1fr) 0 var(--panel-w);
  }
  .agent.resizing {
    user-select: none;
    cursor: col-resize;
  }
  .chat {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
    container-type: inline-size;
    min-height: 0;
  }
  .ahead {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 44px;
    padding: 0 10px 0 16px;
    border-bottom: 1px solid var(--border);
    flex: none;
    min-width: 0;
  }
  /* Only the narrow header groups its parts. */
  .main,
  .who,
  .chips {
    display: contents;
  }
  .chip.fleet > :global(svg) {
    display: none;
  }
  h1 {
    display: flex;
    min-width: 0;
    margin: 0;
    font-size: 14px;
    font-weight: 600;
  }
  .state {
    flex: none;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--bg-2);
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 500;
  }
  .state.waits {
    flex: 0 1 auto;
    min-width: 84px;
    max-width: 55cqw;
  }
  .state[data-state='working'],
  .state[data-state='paused'] {
    background: var(--blue-soft);
    color: var(--blue);
  }
  .state[data-state='needs'] {
    background: var(--amber-soft);
    color: var(--amber);
  }
  .state[data-state='error'] {
    background: var(--red-soft);
    color: var(--red);
  }
  .state[data-state='review'] {
    background: var(--green-soft);
    color: var(--green);
  }
  .meta {
    display: flex;
    gap: 5px;
    min-width: 0;
    margin-left: auto;
    color: var(--text-2);
    font-size: var(--fs-xs);
    white-space: nowrap;
    overflow: hidden;
  }
  .meta .sep {
    color: var(--text-3);
  }
  .meta .cost {
    cursor: help;
    text-decoration: underline dotted var(--text-3);
    text-underline-offset: 2px;
  }
  .meta .cost.plan {
    color: var(--text-3);
  }
  /* Too narrow for all of it in one row: the title goes first. Once it would get less than 180px
     (or than it needs) the chips move to a line of their own below it. */
  @container (max-width: 860px) {
    .ahead {
      height: auto;
      min-height: 44px;
      padding-block: 4px;
    }
    .main {
      display: flex;
      flex: 1 1 auto;
      flex-wrap: wrap;
      align-items: center;
      gap: 3px 9px;
      min-width: 0;
    }
    .who {
      display: flex;
      flex: 1 1 180px;
      align-items: center;
      gap: 9px;
      min-width: 0;
      max-width: max-content;
    }
    .chips {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 4px 6px;
      min-width: 0;
    }
    /* Starts at its shortest and takes the room that is left, so it does not wrap for its length. */
    .state.waits {
      flex: 1 1 84px;
      max-width: max-content;
    }
  }
  @container (max-width: 600px) {
    .meta {
      display: none;
    }
    .chip.fleet {
      padding: 0 5px;
    }
    .chip.fleet > :global(svg) {
      display: block;
    }
    .chip.fleet .lbl {
      display: none;
    }
    /* Little width: a title gets a second line before it is cut. */
    h1 :global(.ie) {
      white-space: normal;
      overflow-wrap: anywhere;
      line-height: 1.25;
    }
    /* Not on the button: WebKit then ends a title that just fits with “…”. */
    h1 :global(.ie > span) {
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      overflow: hidden;
    }
  }
  .hot {
    color: var(--amber);
  }
  .hacts {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: none;
  }
  .errbar {
    padding: 8px 16px;
    border-bottom: 1px solid var(--border);
    background: var(--red-soft);
    color: var(--red);
    font-size: var(--fs-sm);
  }
  /* A share of the visible viewport (`--app-height`, main.ts), not of the layout viewport: with
     the on-screen keyboard up the transcript keeps some room and the cards scroll inside. */
  .reqs {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: calc(var(--app-height, 100vh) * 0.55);
    overflow-y: auto;
    border-radius: var(--r-lg);
  }
  .bottom {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 0 16px 14px;
    max-width: 920px;
    width: 100%;
    margin: 0 auto;
    flex: none;
  }

  .resizer {
    position: relative;
    z-index: 2;
    width: 0;
    cursor: col-resize;
  }
  .resizer::before {
    content: '';
    position: absolute;
    inset: 0 -3px;
  }
  .resizer:hover::after,
  .resizing .resizer::after {
    content: '';
    position: absolute;
    inset: 0 -1px;
    background: var(--accent);
  }
  .panel {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    border-left: 1px solid var(--border);
    background: var(--bg-1);
  }
  .tabs {
    display: flex;
    align-items: stretch;
    gap: 2px;
    height: 44px;
    padding: 0 8px;
    border-bottom: 1px solid var(--border);
    flex: none;
    overflow-x: auto;
    scrollbar-width: none;
  }
  /* Too narrow for every label: the other tabs show their icon only. */
  .tabs.narrow button:not(.on) .lbl {
    display: none;
  }
  .tabs button,
  .mtabs button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 0 10px;
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-2);
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
  }
  .tabs button:hover,
  .mtabs button:hover {
    color: var(--text);
  }
  .tabs button.on,
  .mtabs button.on {
    color: var(--text);
    border-bottom-color: var(--accent);
  }
  .cnt {
    padding: 0 5px;
    border-radius: 99px;
    background: var(--bg-3);
    color: var(--text-2);
    font-size: 10.5px;
  }
  .cnt.run {
    color: var(--blue);
  }
  .pbody {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .mtabs {
    display: none;
  }

  @media (max-width: 860px) {
    /* Phone: header + pane switcher on top, one pane fills the rest. */
    .agent,
    .agent.panel-open {
      display: flex;
      flex-direction: column;
    }
    .chat {
      flex: 1;
    }
    .agent:not([data-mobile='chat']) .chat {
      flex: none;
    }
    .agent:not([data-mobile='chat']) .chat > :global(:not(.ahead):not(.mtabs)) {
      display: none;
    }
    .toggle,
    .resizer,
    .meta {
      display: none;
    }
    .mtabs {
      display: flex;
      height: 38px;
      padding: 0 6px;
      border-bottom: 1px solid var(--border);
      overflow-x: auto;
      flex: none;
    }
    .mtabs button {
      padding: 0 9px;
    }
    .panel {
      flex: 1;
      min-height: 0;
      border-left: 0;
      display: none;
      background: var(--bg);
    }
    .panel .tabs {
      display: none;
    }
    .agent:not([data-mobile='chat']) .panel {
      display: flex;
    }
    .bottom {
      padding: 0 10px 10px;
    }
    .reqs {
      max-height: calc(var(--app-height, 100vh) * 0.4);
    }
    .ahead {
      padding-inline: 12px 6px;
    }
  }
</style>
