<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { formSummary } from '../lib/form';
  import { ago } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { arrange, closedItself, dueLabel, laterLine, outcome, putOff, tomorrow, type NeedsItem } from '../lib/needs';
  import type { AgentSummary, Need } from '../lib/protocol';
  import { href } from '../lib/router.svelte';
  import { track } from '../lib/track';
  import { ui } from '../lib/ui.svelte';
  import { CalendarClock, ChevronDown, CircleAlert, CircleCheck, Inbox, ListChecks, MessageSquareText, Server } from '../lib/icons';
  import DiffCount from './DiffCount.svelte';
  import NeedCard from './NeedCard.svelte';

  // Everything that waits for the user on all hosts: at most three things at once, the rest behind
  // them (`needs.ts` has the order).
  const groups = $derived(arrange(fleet.needsItems, now.value));
  /** Everything on screen as a card or a row, in the order J and K go through it. */
  const listed = $derived([...groups.urgent, ...groups.now, ...groups.dated, ...groups.later]);
  const count = $derived(listed.length);

  let width = $state(1000);
  /** Room for the cards next to each other: all of them show their answers. */
  const wide = $derived(width > 760);
  /** The card that shows its answers where there is no room for all, and the row opened as a card. */
  let opened = $state<string>();
  let laterOpen = $state(false);
  let doneOpen = $state(false);
  let readOpen = $state(false);
  let root = $state<HTMLElement>();

  // Merged pull requests close their entries: look when the list is opened and when it is seen again.
  $effect(() => {
    const look = () => document.visibilityState === 'visible' && fleet.checkNeeds();
    if (fleet.ready) look();
    document.addEventListener('visibilitychange', look);
    return () => document.removeEventListener('visibilitychange', look);
  });

  const showsAnswers = (i: NeedsItem, at: number) => wide || (opened ? opened === i.key : at === 0);

  function text(i: NeedsItem): string {
    if (i.need) return i.need.title;
    if (i.kind === 'stopped') return `${i.agent ? fleet.nameOf(i.agent) : 'An agent'} stopped`;
    const p = i.request?.payload;
    if (!p) return 'Question';
    if (p.method === 'secret') return `${p.name} is needed`;
    if (p.method === 'form') return formSummary(p.html);
    return p.method === 'ask' ? (p.questions[0]?.question ?? 'Question') : p.title;
  }
  const projectOf = (i: NeedsItem) => i.need?.projectName ?? fleet.project(i.host, i.agent?.projectId)?.name;
  function when(i: NeedsItem): string {
    if (putOff(i, now.value)) return i.until! <= tomorrow(now.value) ? 'back tomorrow' : `back ${new Date(i.until!).toLocaleDateString()}`;
    return i.need?.due && groups.dated.includes(i) ? dueLabel(i.need.due, now.value) : ago(i.ts, now.value);
  }

  // ─── Hosts whose part is missing ───────────────────────────────────────────────────────────
  const gaps = $derived(
    fleet.hostList
      .filter((h) => !fleet.hostFilter || h.id === fleet.hostFilter)
      .flatMap((h) => {
        if (!h.online) {
          const known = fleet.needsItems.some((i) => i.host === h.id);
          return [`${h.name} is offline, its entries ${known ? 'may be out of date' : 'are missing here'}`];
        }
        return fleet.ready && !fleet.needsSupported(h.id) && fleet.hostLoaded(h.id) ? [`${h.name} runs an older Coocoo: only its questions and stopped agents are listed`] : [];
      }),
  );
  const done = $derived(fleet.needsDone);
  const itself = $derived(done.filter(closedItself).length);

  async function reopen(n: Need) {
    try {
      await fleet.reopenNeed(n);
    } catch (err) {
      ui.error('Could not reopen it', err);
    }
  }
  async function markRead(a: AgentSummary) {
    try {
      await fleet.call('agents.markRead', { id: a.id }, a.hostId);
      fleet.agents[`${a.hostId}:${a.id}`] = { ...a, unread: false };
    } catch (err) {
      ui.error('Could not mark as read', err);
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || ui.dialog || ui.paletteOpen || (e.key !== 'j' && e.key !== 'k')) return;
    if (/^(INPUT|TEXTAREA|SELECT)$/.test((e.target as HTMLElement).tagName)) return;
    const stops = Array.from(root?.querySelectorAll<HTMLElement>('[data-q]') ?? []);
    if (!stops.length) return;
    e.preventDefault();
    track('shortcut', { meta: { key: e.key } });
    const at = stops.findIndex((s) => s.contains(document.activeElement));
    const next = at < 0 ? 0 : Math.max(0, Math.min(stops.length - 1, at + (e.key === 'j' ? 1 : -1)));
    stops[next].focus();
  }
</script>

<svelte:window {onkeydown} />

{#snippet rows(items: NeedsItem[], from: number)}
  <div class="rows card">
    {#each items as i, n (i.key)}
      {#if opened === i.key}
        <div class="unfolded"><NeedCard item={i} index={from + n} /></div>
      {:else}
        <button class="row" class:offline={i.offline} data-q={from + n} onclick={() => (opened = i.key)}>
          {#if i.kind === 'todo'}<ListChecks size={14} />{:else if i.kind === 'stopped'}<CircleAlert size={14} />{:else}<MessageSquareText size={14} />{/if}
          <span class="what"><span class="ellipsis">{text(i)}</span><span class="from ellipsis">{projectOf(i)}</span></span>
          <span class="at num">{when(i)}</span>
        </button>
      {/if}
    {/each}
  </div>
{/snippet}

<section aria-label="Needs you" class="needs" bind:this={root} bind:clientWidth={width}>
  <h2>
    <Inbox size={15} /> Needs you <span class="count num">{count}</span>
    {#if count}<span class="keys faint"><span class="kbd">J</span><span class="kbd">K</span> to move · <span class="kbd">↵</span> to answer · <span class="kbd">L</span> later</span>{/if}
  </h2>

  {#each groups.urgent as i, n (i.key)}<NeedCard item={i} index={n} />{/each}

  {#if groups.now.length}
    <h3>Now <span class="count num">{groups.now.length}</span></h3>
    <div class="now" class:wide style:--n={Math.min(3, groups.now.length)}>
      {#each groups.now as i, n (i.key)}
        <NeedCard item={i} index={groups.urgent.length + n} open={i.kind === 'todo' || i.kind === 'stopped' || showsAnswers(i, n)} onopen={() => (opened = i.key)} />
      {/each}
    </div>
  {:else if !groups.urgent.length}
    <div class="card calm"><CircleCheck size={16} /><span>Nothing needs you right now.</span></div>
  {/if}

  {#if groups.dated.length || groups.later.length}
    <div class="behind" class:wide={wide && !!groups.dated.length && !!groups.later.length}>
      {#if groups.dated.length}
        <div>
          <h3><CalendarClock size={13} /> With a date <span class="count num">{groups.dated.length}</span></h3>
          {@render rows(groups.dated, groups.urgent.length + groups.now.length)}
        </div>
      {/if}
      {#if groups.later.length}
        {@const line = laterLine(groups.later, now.value, (ts) => ago(ts, now.value))}
        <div>
          <h3>Later <span class="count num">{groups.later.length}</span>{#if wide}<span class="from">{line.detail}</span>{/if}</h3>
          <!-- Without room for all of it, one line says what is behind it. -->
          {#if !wide}
            <button class="fold card" aria-expanded={laterOpen} onclick={() => (laterOpen = !laterOpen)}>
              <Inbox size={14} />
              <span class="what"><span>{line.title}</span><span class="from">{line.detail}</span></span>
              <span class="caret" class:open={laterOpen}><ChevronDown size={15} /></span>
            </button>
          {/if}
          {#if wide || laterOpen}{@render rows(groups.later, groups.urgent.length + groups.now.length + groups.dated.length)}{/if}
        </div>
      {/if}
    </div>
  {/if}

  {#if done.length || fleet.finished.length || gaps.length}
    <div class="lines">
      {#if done.length}
        <button class="line" aria-expanded={doneOpen} onclick={() => (doneOpen = !doneOpen)}><CircleCheck size={14} />Done today: {done.length}{itself ? ` · ${itself} closed by ${itself === 1 ? 'itself' : 'themselves'}` : ''}</button>
      {/if}
      {#if fleet.finished.length}
        <button class="line" aria-expanded={readOpen} onclick={() => (readOpen = !readOpen)}>{fleet.finished.length} finished agent{fleet.finished.length === 1 ? '' : 's'} to read</button>
      {/if}
      {#each gaps as gap (gap)}<span class="line gap"><Server size={13} />{gap}</span>{/each}
    </div>
  {/if}
  {#if doneOpen && done.length}
    <div class="rows card">
      {#each done as n (`${n.hostId}:${n.id}`)}
        <div class="row still">
          <CircleCheck size={14} />
          <span class="what"><span>{n.title}</span><span class="from">{[n.projectName, outcome(n), n.closed!.why === 'agent' ? undefined : n.closed!.note].filter(Boolean).join(' · ')}</span></span>
          <button class="btn ghost sm" onclick={() => reopen(n)}>Reopen</button>
        </div>
      {/each}
    </div>
  {/if}
  {#if readOpen && fleet.finished.length}
    <div class="rows card">
      {#each fleet.finished as a (`${a.hostId}:${a.id}`)}
        <div class="row still">
          <a class="what" href={href({ name: 'agent', host: a.hostId, id: a.id })}><span class="ellipsis">{fleet.nameOf(a)}</span>{#if a.preview}<span class="from ellipsis">{a.preview}</span>{/if}</a>
          {#if a.diff}<DiffCount add={a.diff.additions} del={a.diff.deletions} files={a.diff.files} />{/if}
          <span class="at num">{ago(a.lastActivityAt, now.value)}</span>
          <button class="btn ghost sm" onclick={() => markRead(a)}>Mark read</button>
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .needs {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  h2,
  h3 {
    display: flex;
    align-items: center;
    gap: 7px;
    margin: 0;
    font-weight: 600;
  }
  h2 {
    font-size: var(--fs-lg);
  }
  h3 {
    margin-top: 4px;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .count {
    color: var(--text-3);
    font-weight: 500;
  }
  .keys {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    margin-left: auto;
    font-size: var(--fs-sm);
    font-weight: 400;
  }
  .now {
    display: grid;
    gap: 10px;
  }
  .now.wide {
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
  }
  .behind {
    display: grid;
    gap: 10px;
    grid-template-columns: minmax(0, 1fr);
    align-items: start;
  }
  .behind.wide {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .behind > div {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .calm {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 14px 16px;
    color: var(--text-2);
  }
  .calm > :global(svg) {
    color: var(--green);
  }
  .rows {
    overflow: hidden;
  }
  .row,
  .fold {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-height: 40px;
    padding: 8px 12px;
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  .row {
    border: 0;
    background: transparent;
  }
  .rows > * + * {
    border-top: 1px solid var(--border);
  }
  .row:not(.still):hover,
  .fold:hover {
    background: var(--bg-hover);
  }
  .still {
    cursor: default;
  }
  .row > :global(svg),
  .fold > :global(svg) {
    flex: none;
    color: var(--text-3);
  }
  .row.offline {
    opacity: 0.55;
  }
  .what {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 8px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .what > :global(.ellipsis) {
    max-width: 100%;
  }
  h3 .from {
    margin-left: auto;
    font-weight: 400;
  }
  .from {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .at {
    flex: none;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .caret {
    display: flex;
    transition: transform var(--t-fast) var(--ease);
  }
  .caret.open {
    transform: rotate(180deg);
  }
  .unfolded > :global(.need) {
    border: 0;
    border-radius: 0;
  }
  .lines {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 18px;
  }
  .line {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 28px;
    padding: 0 4px;
    border: 0;
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  button.line:hover {
    color: var(--text);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .gap {
    color: var(--text-3);
    cursor: default;
  }
  @media (max-width: 640px) {
    .keys {
      display: none;
    }
    .row,
    .fold {
      min-height: 52px;
    }
    .what {
      flex-direction: column;
      flex-wrap: nowrap;
      align-items: stretch;
    }
    .lines {
      flex-direction: column;
      align-items: flex-start;
    }
    button.line,
    .still .btn {
      min-height: 44px;
    }
  }
</style>
