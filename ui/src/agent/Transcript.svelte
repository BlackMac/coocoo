<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { fleet, key, type Outgoing, type Timeline } from '../lib/fleet.svelte';
  import type { AgentSummary, TimelineItem } from '../lib/protocol';
  import { base64Bytes } from '../lib/images';
  import { copyText } from '../lib/clipboard';
  import { Tail } from '../lib/tail.svelte';
  import { ui } from '../lib/ui.svelte';
  import { ArrowDown } from '../lib/icons';
  import WaitText from '../components/WaitText.svelte';
  import ItemList from './ItemList.svelte';
  import UserItem from './UserItem.svelte';
  import TaskBar from './TaskBar.svelte';

  /** `at`: a moment (Unix ms) to scroll to and highlight once the timeline is loaded. */
  let { timeline, agent, at }: { timeline: Timeline; agent: AgentSummary; at?: number } = $props();

  let scroller = $state<HTMLDivElement>();
  let content = $state<HTMLDivElement>();
  const tail = new Tail();

  const working = $derived(!agent.paused && (agent.status === 'running' || agent.status === 'starting'));

  const agentKey = $derived(key(agent.hostId, agent.id));
  const outbox = $derived(fleet.outbox[agentKey] ?? []);
  /** Prompts starting a turn, shown provisionally until omp's `user` item replaces them. */
  const pending = $derived(outbox.filter((e) => e.target === 'transcript'));

  const asItem = (e: Outgoing): TimelineItem => ({
    seq: 0,
    id: `outbox:${e.id}`,
    ts: e.sentAt,
    kind: 'user',
    text: e.message.trim(),
    images: e.images.map((im, i) => ({ name: String(i), mime: im.mimeType, size: base64Bytes(im.data) })),
  });
  /** The images being sent, shown from the composer's data until the daemon stored them. */
  const localImages = (e: Outgoing) => e.images.map((im) => `data:${im.mimeType};base64,${im.data}`);

  function edit(e: Outgoing) {
    fleet.discard(agentKey, e.id);
    ui.restoreDraft(agentKey, e.draft);
  }

  /** Takes the latest fresh start back: the earlier session continues with the same message. */
  async function keepContext() {
    try {
      fleet.agents[agentKey] = await fleet.call('agents.keepContext', { id: agent.id }, agent.hostId, 60_000);
    } catch (err) {
      ui.error('Could not go back to the full context', err);
    }
  }

  /** The ways out of a failed turn (a rate limit or quota), offered on its error block. */
  const erroractions = $derived(
    agent.status === 'error'
      ? {
          model: () => (ui.modelPicker = agentKey),
          retry: () => fleet.sendPrompt(agent.hostId, agent.id, { message: '/retry', images: [], draft: { text: '/retry', images: [], elements: [], files: [] } }, 'auto'),
        }
      : undefined,
  );

  // Sending jumps to the tail, even when scrolled up.
  let outboxSize = 0;
  $effect(() => {
    const n = outbox.length;
    if (n > outboxSize && scroller) {
      void tick().then(() => tail.toEnd());
    }
    outboxSize = n;
  });

  $effect(() => (scroller && content ? tail.attach(scroller, content) : undefined));

  // A sent message makes way for the stored one: at the tail again before the browser reports the
  // jump in between as a scroll.
  $effect(() => {
    void pending.length;
    void timeline.items.length;
    untrack(() => tail.follow());
  });

  $effect(() => {
    if (timeline.loaded && scroller) untrack(() => (tail.toEnd(), void older()));
  });

  /** Loads what comes before while the top is near. A page of folded reports can add a few lines or
   *  none, with nothing to scroll that would load the next one. */
  async function older() {
    for (let pages = 0; pages < 5 && scroller && scroller.scrollTop < 300; pages++) {
      if (!(await timeline.loadOlder())) return;
      await tick();
    }
  }

  // What the user reads stays in its place when older messages come in above it.
  let oldest: string | undefined;
  let reading: { el: Element; top: number }[] = [];
  $effect.pre(() => {
    const first = timeline.items[0]?.id;
    if (first === oldest) return;
    oldest = first;
    if (!scroller || !content || untrack(() => tail.stick)) return;
    const { top, bottom } = scroller.getBoundingClientRect();
    for (const el of content.children) {
      const box = el.getBoundingClientRect();
      if (box.top >= bottom) break;
      if (box.bottom > top && !el.matches('.older')) reading.push({ el, top: box.top });
    }
  });
  $effect(() => {
    void timeline.items[0]?.id;
    const kept = reading.find((r) => r.el.isConnected);
    reading = [];
    if (kept && scroller) scroller.scrollTop += kept.el.getBoundingClientRect().top - kept.top;
  });

  /** Older pages loaded at most while looking for `at`, so a far-off moment cannot load everything. */
  const MAX_AT_PAGES = 20;
  let highlight = $state<string>();
  let jumpedTo: number | undefined;

  $effect(() => {
    if (!at || at === jumpedTo || !timeline.loaded || !scroller) return;
    jumpedTo = at;
    void jumpTo(at);
  });

  async function jumpTo(ms: number) {
    tail.stick = false;
    // The first item at or after `ms` may sit in an older page while the oldest loaded one is still later.
    for (let pages = 0; pages < MAX_AT_PAGES && timeline.hasMore && (timeline.items[0]?.ts ?? 0) >= ms; pages++) {
      if (!(await timeline.loadOlder())) break;
    }
    const target = timeline.items.find((it) => it.ts >= ms) ?? timeline.items.at(-1);
    if (!target) return;
    highlight = target.id;
    await tick();
    const el = scroller?.querySelector('.at');
    el?.scrollIntoView({ block: 'center' });
    // Items above render lazily (`content-visibility`), so their real height can shift the target once more.
    requestAnimationFrame(() => el?.scrollIntoView({ block: 'center' }));
    setTimeout(() => {
      if (highlight === target.id) highlight = undefined;
    }, 2600);
  }

  function onscroll() {
    tail.scrolled();
    void older();
  }

  function onclick(e: MouseEvent) {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>('[data-copy]');
    if (!btn) return;
    const code = btn.closest('.md-code')?.querySelector('code')?.textContent ?? '';
    copyText(code).then(
      () => {
        btn.textContent = 'Copied';
        setTimeout(() => (btn.textContent = 'Copy'), 1200);
      },
      (err) => ui.error('Copy failed', err),
    );
  }
</script>

<div class="wrap">
  {#if agent.task}<TaskBar {agent} task={agent.task} onjump={jumpTo} />{/if}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="scroller" class:reading={!tail.stick} bind:this={scroller} {onscroll} {onclick}>
    <div class="content" bind:this={content}>
      {#if timeline.hasMore}
        <div class="older">{#if timeline.loading}<span class="spinner"></span>{:else}<button class="btn ghost sm" onclick={older}>Load earlier messages</button>{/if}</div>
      {:else if timeline.loaded}
        <div class="start faint">Session started {new Date(agent.createdAt).toLocaleString()}</div>
      {/if}
      {#if !timeline.loaded && timeline.loading}
        <div class="loading"><span class="spinner"></span></div>
      {:else if timeline.error && !timeline.loaded}
        <div class="empty"><strong>Could not load the transcript</strong><span>{timeline.error}</span><button class="btn sm" onclick={() => timeline.load()}>Retry</button></div>
      {:else if timeline.loaded && !timeline.items.length && !pending.length}
        <div class="empty"><strong>No messages yet</strong><span>Send the first prompt below.</span></div>
      {/if}
      <ItemList
        items={timeline.items}
        host={agent.hostId}
        agentId={agent.id}
        projectId={agent.projectId}
        {highlight}
        {erroractions}
        freshUndo={agent.freshUndo}
        onkeepcontext={keepContext}
        reading={!tail.stick}
        onunfold={() => (tail.stick = false)}
        onsubagent={(item, s) => ui.showSubagent(agentKey, `${item.id}/${s.id}`, { agentId: agent.id, projectId: agent.projectId ?? undefined })}
      />
      {#each pending as e (e.id)}
        <UserItem
          item={asItem(e)}
          local={localImages(e)}
          pending={e.state !== 'failed'}
          failed={e.state === 'failed' ? (e.error ?? 'Not sent') : undefined}
          onretry={() => fleet.retry(agentKey, e.id)}
          onedit={() => edit(e)}
          ondiscard={() => fleet.discard(agentKey, e.id)}
        />
      {/each}
      {#if working}
        <div class="working"><span class="dots"><i></i><i></i><i></i></span>{agent.todos?.current ?? 'Working…'}</div>
      {/if}
    </div>
  </div>
  {#if !tail.stick}
    <button class="jump btn sm" onclick={() => tail.toEnd(true)}><ArrowDown size={13} /> Latest{#if agent.wait && agent.status === 'running'}<span class="jwait"><WaitText wait={agent.wait} host={agent.hostId} /></span>{/if}</button>
  {/if}
</div>

<style>
  .wrap {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .scroller {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-anchor: none;
  }
  /* Items above get their real height once they come near: what is read stays in its place. */
  .reading {
    overflow-anchor: auto;
  }
  .content {
    max-width: 920px;
    margin: 0 auto;
    padding: 16px 16px 20px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .content > :global(*) {
    content-visibility: auto;
    contain-intrinsic-size: auto 60px;
  }
  .older,
  .start {
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: var(--fs-xs);
  }
  /* The spinner takes as much room as the button. */
  .older {
    min-height: 24px;
  }
  .loading {
    display: grid;
    place-items: center;
    padding: 48px;
  }
  .working {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .dots {
    display: inline-flex;
    gap: 3px;
  }
  .dots i {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--blue);
    animation: blink 1.2s infinite both;
  }
  .dots i:nth-child(2) {
    animation-delay: 0.2s;
  }
  .dots i:nth-child(3) {
    animation-delay: 0.4s;
  }
  @keyframes blink {
    0%,
    80%,
    100% {
      opacity: 0.25;
    }
    40% {
      opacity: 1;
    }
  }
  .jump {
    position: absolute;
    left: 50%;
    bottom: 10px;
    transform: translateX(-50%);
    box-shadow: var(--shadow-pop);
    border: 0;
  }
  /* The wait itself may be scrolled out of view. */
  .jump {
    max-width: calc(100% - 20px);
  }
  .jwait {
    min-width: 0;
    padding-left: 7px;
    border-left: 1px solid var(--border-strong);
    color: var(--blue);
    font-weight: 400;
  }
  @media (max-width: 640px) {
    .content {
      padding: 12px 10px 16px;
    }
  }
</style>
