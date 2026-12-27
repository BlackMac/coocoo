<script lang="ts">
  // Swarm: every agent of every linked host as a network, with who writes to whom and who started
  // whom. The picture is a canvas (`swarm/graph.ts`); the list shows the same agents as text.
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { dateTime } from '../lib/format';
  import { ListTodo, Maximize, Waypoints, ZoomIn, ZoomOut } from '../lib/icons';
  import { track } from '../lib/track';
  import { ui } from '../lib/ui.svelte';
  import { Graph } from '../swarm/graph';
  import type { HostNode } from '../swarm/model';
  import { PERSON } from '../swarm/model';
  import { agentName, plural } from '../swarm/names';
  import RoleIcon from '../swarm/RoleIcon.svelte';
  import { ROLES } from '../swarm/shapes';
  import { PERIODS, source } from '../swarm/source.svelte';
  import SwarmCard from '../swarm/SwarmCard.svelte';
  import SwarmList from '../swarm/SwarmList.svelte';

  let canvas = $state<HTMLCanvasElement>();
  let overlay = $state<HTMLCanvasElement>();
  let graph = $state.raw<Graph>();
  let onScreen = $state(document.visibilityState === 'visible');
  let selected = $state(source.selected);
  let listed = $state(source.listed);
  let whole = $state(source.saved?.graph.whole ?? true);
  let stageWidth = $state(0);
  let legendHeight = $state(0);
  let cardWidth = $state(0);
  let cardHeight = $state(0);

  source.run(() => onScreen);

  const swarm = $derived(source.swarm);
  const phrase = $derived(PERIODS.find((p) => p.days === source.days)!.phrase);
  const known = $derived(!!swarm && !!selected && (selected === PERSON || swarm.agents.some((a) => a.id === selected)));
  const roles = $derived(ROLES.filter((r) => swarm?.agents.some((a) => a.role === r.role)));
  /** Wide enough for the card beside the picture instead of over it. */
  const beside = $derived(stageWidth >= 700);

  function hostNote(host: HostNode): string {
    const agents = plural(host.count, 'agent');
    if (host.status === 'loading') return 'loading…';
    if (host.status === 'offline') return host.counted || host.count ? `offline, as of ${dateTime(host.at!)}` : 'offline, no data';
    if (host.status === 'old') return `${agents}, older Coocoo`;
    if (host.status === 'failed') return host.counted ? `${agents}, as of ${dateTime(host.at!)}` : `${agents}, no numbers`;
    return `${agents} ${phrase}`;
  }

  /** The hosts something is missing of, in a line. */
  const summary = $derived(
    (swarm?.hosts ?? [])
      .flatMap((h) => {
        const what = { ok: '', loading: 'loading', offline: 'offline', old: 'older Coocoo', failed: 'no answer' }[h.status];
        const why = what || (h.logOff ? 'usage log off' : h.since ? `only since ${new Date(h.since).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}` : '');
        return why ? [`${h.label} (${why})`] : [];
      })
      .join(', '),
  );

  /** What is missing in the picture, and why. */
  const notices = $derived.by(() => {
    const out: string[] = [];
    for (const h of swarm?.hosts ?? []) {
      if (h.status === 'offline') {
        out.push(h.counted || h.count ? `${h.label} is offline. Shown is what it said last, on ${dateTime(h.at!)}.` : `${h.label} is offline: its agents and the messages to them are missing here.`);
      } else if (h.status === 'old') {
        const version = fleet.host(h.id)?.version;
        out.push(`${h.label} runs an older Coocoo${version ? ` (${version})` : ''}: its agents are shown, but not their turns, the messages to them, or deleted ones. Update it to see them.`);
      } else if (h.status === 'failed') out.push(`${h.label} does not answer (${source.errors[h.id]}). ${h.counted ? `Shown is what it said on ${dateTime(h.at!)}.` : 'Turns and messages to its agents are missing.'}`);
      else if (h.status === 'loading') out.push(`Waiting for the numbers of ${h.label}…`);
      if (h.logOff) out.push(`${h.label} does not record its usage (Hosts & Settings), so nothing new is counted there.`);
      else if (h.since) out.push(`${h.label}: complete only since ${dateTime(h.since)}, when its usage log begins.`);
    }
    if (swarm && !swarm.agents.length && !out.length) out.push(`No agent was active ${phrase}.`);
    return out;
  });

  $effect(() => {
    if (!canvas || !overlay) return;
    const kept = untrack(() => (source.saved?.swarm === viewKey() ? source.saved.graph : undefined));
    const made = new Graph(
      canvas,
      overlay,
      {
        onSelect: (id) => (selected = id),
        onView: (value) => (whole = value),
        agentName: (node) => agentName(node, source.swarm!),
        hostNote,
        personLabel: (node) => `You: ${plural(node.weight, 'message')}`,
      },
      kept,
    );
    graph = made;
    return () => {
      const graphState = made.save();
      source.saved = graphState && { swarm: viewKey(), graph: graphState };
      made.destroy();
      graph = undefined;
    };
  });

  /** Of what a kept picture shows. */
  const viewKey = () => `${source.days} ${fleet.hostFilter ?? ''}`;

  let shownKey = '';
  let shownEpoch = source.epoch;
  $effect(() => {
    if (!graph || !swarm) return;
    // The new period's numbers are on their way.
    if (swarm.days !== source.days) return;
    const key = viewKey();
    const fresh = (shownKey !== '' && shownKey !== key) || (shownEpoch !== source.epoch && !graph.touched);
    shownKey = key;
    shownEpoch = source.epoch;
    untrack(() => {
      graph!.setData(swarm, fresh);
      if (selected && !known) select(null);
      else if (selected !== graph!.selected) graph!.select(selected);
    });
  });

  $effect(() => {
    void ui.theme;
    // After the attribute on the root element changed.
    const frame = requestAnimationFrame(() => graph?.setTheme());
    return () => cancelAnimationFrame(frame);
  });
  $effect(() => graph?.setVisible(onScreen && !listed));
  $effect(() => {
    const open = known;
    graph?.setInset({ right: open && beside ? cardWidth + 24 : 0, bottom: open && !beside ? cardHeight + 8 : legendHeight });
  });
  $effect(() => {
    source.selected = selected;
    source.listed = listed;
  });

  function select(id: string | null, jump = false) {
    if (graph) graph.select(id, jump);
    selected = id;
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !selected || ui.dialog || ui.paletteOpen || ui.drawerOpen || e.defaultPrevented) return;
    select(null);
  }
</script>

<svelte:window {onkeydown} />
<svelte:document onvisibilitychange={() => (onScreen = document.visibilityState === 'visible')} />

<div class="swarm">
  <header>
    <h1>Swarm</h1>
    <div class="seg" role="group" aria-label="Period">
      {#each PERIODS as p (p.days)}
        <button class:on={source.days === p.days} aria-pressed={source.days === p.days} onclick={() => source.setDays(p.days)}>{p.label}</button>
      {/each}
    </div>
    <span class="fill"></span>
    <button
      class="btn toggle"
      onclick={() => {
        listed = !listed;
        track('tab', { meta: { tab: listed ? 'swarm.list' : 'swarm.picture' } });
      }}
    >
      {#if listed}<Waypoints size={14} />Picture{:else}<ListTodo size={14} />List{/if}
    </button>
  </header>
  {#if notices.length}
    <div class="notices" role="status">
      {#if summary}
        <details>
          <summary>Incomplete: {summary}</summary>
          {#each notices as text (text)}<p>{text}</p>{/each}
        </details>
      {:else}{#each notices as text (text)}<p>{text}</p>{/each}{/if}
    </div>
  {/if}
  <div class="stage" bind:clientWidth={stageWidth}>
    <div class="picture" class:hidden={listed}>
      <div class="layers" role="img" aria-label={`Network of ${plural(swarm?.agents.length ?? 0, 'agent')}. “List” shows the same agents as text.`}>
        <canvas bind:this={canvas} class="graph"></canvas>
        <canvas bind:this={overlay} class="overlay"></canvas>
      </div>
      {#if !swarm}<div class="wait"><span class="spinner"></span></div>{/if}
      <div class="zoom">
        <button class="btn icon" aria-label="Zoom in" title="Zoom in" onclick={() => graph?.zoom(1.6)}><ZoomIn size={15} /></button>
        <button class="btn icon" aria-label="Zoom out" title="Zoom out" onclick={() => graph?.zoom(1 / 1.6)}><ZoomOut size={15} /></button>
        <button class="btn icon" aria-label="Show everything" title="Show everything" disabled={whole} onclick={() => graph?.reset()}><Maximize size={15} /></button>
      </div>
      {#if !known || beside}
        <div class="legend" bind:offsetHeight={legendHeight}>
          {#each roles as r (r.role)}<span><RoleIcon role={r.role} />{r.label}</span>{/each}
          <span class="faint">Size: turns · Ring: working · Hollow: asleep, paused or gone{beside ? ' · Lines: messages, thin ones: starts' : ''}</span>
        </div>
      {/if}
    </div>
    {#if listed && swarm}
      <div class="listwrap" style:padding-bottom={known && !beside ? `${cardHeight + 16}px` : undefined} style:padding-right={known && beside ? `${cardWidth + 28}px` : undefined}>
        <SwarmList {swarm} {selected} period={phrase} onselect={(id) => select(id, true)} />
      </div>
    {/if}
    {#if swarm && selected && known}
      <div class="cardwrap" class:beside bind:offsetWidth={cardWidth} bind:offsetHeight={cardHeight}>
        <SwarmCard {swarm} id={selected} period={phrase} onselect={(id) => select(id, true)} />
      </div>
    {/if}
  </div>
</div>

<style>
  .swarm {
    --sw-agent: #5b93d3;
    --sw-user: #a58bff;
    --sw-schedule: #3fbdb4;
    --sw-coordinator: #ec6fa5;
    --sw-api: #c99262;
    --sw-unknown: #858992;
    --sw-person: #69b98c;
    --sw-line: #3f4650;
    --sw-strong: #aeb9c8;
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  :global([data-theme='light']) .swarm {
    --sw-agent: #3f76b0;
    --sw-user: #7c55d9;
    --sw-schedule: #14857e;
    --sw-coordinator: #c42f72;
    --sw-api: #9a6330;
    --sw-unknown: #7d828b;
    --sw-person: #2b7a4f;
    --sw-line: #bcc5d0;
    --sw-strong: #3a475a;
  }
  header {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 12px 16px 10px;
    flex: none;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  .fill {
    flex: 1;
  }
  .seg {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg-2);
  }
  .seg button {
    all: unset;
    padding: 3px 10px;
    border-radius: var(--r-sm);
    color: var(--text-2);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .seg button:hover {
    color: var(--text);
  }
  .seg button.on {
    background: var(--bg-active);
    color: var(--text);
  }
  .seg button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .notices {
    flex: none;
    max-height: 35%;
    overflow-y: auto;
    margin: 0 16px 8px;
    padding: 6px 10px;
    border-radius: var(--r);
    background: var(--amber-soft);
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  summary {
    cursor: pointer;
  }
  .notices p {
    margin: 2px 0;
  }
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    border-top: 1px solid var(--border);
    overflow: hidden;
  }
  .picture,
  .layers,
  canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  .picture.hidden {
    visibility: hidden;
  }
  .graph {
    touch-action: none;
    cursor: grab;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  .overlay {
    pointer-events: none;
  }
  .wait {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    pointer-events: none;
  }
  .zoom {
    position: absolute;
    top: 10px;
    left: 10px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .legend {
    position: absolute;
    inset: auto 0 0;
    display: flex;
    flex-wrap: wrap;
    gap: 2px 14px;
    padding: 6px 16px calc(8px + env(safe-area-inset-bottom));
    background: var(--bg);
    color: var(--text-2);
    font-size: var(--fs-xs);
    pointer-events: none;
  }
  .legend span {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
  .listwrap {
    position: absolute;
    inset: 0;
    overflow-y: auto;
    padding: 16px 16px 40px;
  }
  .cardwrap {
    position: absolute;
    inset: auto 0 0;
    max-height: 55%;
    display: flex;
    flex-direction: column;
  }
  .cardwrap :global(.swcard) {
    border-top: 1px solid var(--border-strong);
    padding-bottom: calc(14px + env(safe-area-inset-bottom));
  }
  .cardwrap.beside {
    inset: 12px 12px auto auto;
    width: 320px;
    max-height: calc(100% - 24px);
  }
  .cardwrap.beside :global(.swcard) {
    border: 0;
    border-radius: var(--r-lg);
    padding-bottom: 14px;
  }
  @media (pointer: coarse) {
    .seg button {
      padding: 8px 14px;
    }
    .toggle {
      height: 38px;
    }
    .zoom .btn {
      width: 40px;
      height: 40px;
    }
  }
  @media (max-width: 600px) {
    header {
      padding: 10px 12px 8px;
      gap: 10px;
    }
    .notices {
      margin: 0 12px 8px;
    }
    .legend {
      padding-inline: 12px;
      gap: 1px 10px;
    }
  }
  @media (max-height: 480px) {
    .legend {
      display: none;
    }
  }
</style>
