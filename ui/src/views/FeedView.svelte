<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { now } from '../lib/clock.svelte';
  import { RpcError } from '../lib/client';
  import { ui } from '../lib/ui.svelte';
  import { Settings, TriangleAlert } from '../lib/icons';
  import type { FeedEntry, FeedPage, RunningPage } from '../lib/protocol';
  import { byDay, dayName } from '../lib/days';
  import { merged, sourceKey, type FeedSource } from '../feed/feed';
  import CommentButton from '../feed/CommentButton.svelte';
  import Comments from '../feed/Comments.svelte';
  import FeedPost from '../feed/FeedPost.svelte';
  import MoveDialog from '../feed/MoveDialog.svelte';
  import ProjectMark from '../feed/ProjectMark.svelte';
  import SmallChanges from '../feed/SmallChanges.svelte';
  import RunningPages from '../feed/RunningPages.svelte';
  import { listed } from '../feed/pages';

  // What is finished in the projects of all hosts: a post for each thing the user can use now,
  // fixes and polish as a list beside it, and what runs right now (on phones behind tabs).
  const PAGE = 100;

  let feeds = $state<Record<string, FeedPage>>({});
  let older = $state<Record<string, boolean>>({});
  let failed = $state<Record<string, string>>({});
  let limit = $state(PAGE);
  let source = $state('');
  let tab = $state<'posts' | 'running' | 'small'>('posts');
  /** What runs, by host; `null`: its Coocoo does not know that yet. */
  let pages = $state<Record<string, RunningPage[] | null>>({});
  let pagesFailed = $state<Record<string, string>>({});

  $effect(() => {
    void fleet.feedChanges;
    const size = limit;
    if (fleet.conn !== 'open') return;
    const hosts = fleet.hostList.filter((h) => h.online).map((h) => h.id);
    untrack(() => hosts.forEach((h) => void load(h, size)));
  });

  // Who takes comments follows the coordinators.
  const leading = $derived(Object.values(fleet.coordinators).map((c) => `${c.projectId} ${c.agentId} ${c.enabled}`).sort().join());
  let led: string | undefined;
  $effect(() => {
    if (led !== undefined && led !== leading) untrack(() => fleet.feedChanges++);
    led = leading;
  });

  // Somebody looks: every host sees whether something got there meanwhile.
  $effect(() => {
    if (fleet.conn !== 'open') return;
    const look = () => {
      if (document.visibilityState !== 'visible') return;
      fleet.feedChanges++;
      for (const h of fleet.hostList) if (h.online) fleet.send('feed.check', {}, h.id);
    };
    untrack(look);
    document.addEventListener('visibilitychange', look);
    return () => document.removeEventListener('visibilitychange', look);
  });

  // What runs is looked at only while somebody looks: at once, then once a minute.
  $effect(() => {
    if (fleet.conn !== 'open') return;
    const hosts = fleet.hostList.filter((h) => h.online).map((h) => h.id);
    const look = () => {
      if (document.visibilityState === 'visible') for (const h of hosts) void loadPages(h);
    };
    untrack(look);
    const timer = setInterval(look, 60_000);
    document.addEventListener('visibilitychange', look);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', look);
    };
  });
  let heard: Record<string, number> = {};
  $effect(() => {
    for (const [host, n] of Object.entries(fleet.pagesChanges)) {
      if (heard[host] !== n && document.visibilityState === 'visible') untrack(() => void loadPages(host));
      heard[host] = n;
    }
  });

  async function loadPages(host: string) {
    try {
      pages[host] = await fleet.call('pages.list', undefined, host);
      delete pagesFailed[host];
    } catch (err) {
      if (err instanceof RpcError && err.code === 'unknown_method') pages[host] = null;
      else pagesFailed[host] = err instanceof Error ? err.message : String(err);
    }
  }

  async function load(host: string, limit: number) {
    try {
      feeds[host] = await fleet.call('feed.list', { limit }, host);
      delete older[host];
      delete failed[host];
      if (document.visibilityState !== 'visible') return;
      const ids = feeds[host].entries.filter((e) => !e.seenAt || e.comments?.some((c) => c.replies?.some((r) => !r.seenAt))).map((e) => e.id);
      if (ids.length) fleet.call('feed.seen', { ids }, host).catch(() => {});
    } catch (err) {
      if (err instanceof RpcError && err.code === 'unknown_method') older[host] = true;
      else failed[host] = err instanceof Error ? err.message : String(err);
    }
  }

  const projectOf = (e: FeedEntry) => fleet.project(e.hostId, e.projectId);
  const nameOf = (e: FeedEntry) => projectOf(e)?.name ?? e.projectName;
  const keyOf = (e: FeedEntry) => sourceKey(e, projectOf(e));
  /** Without hosts that are not linked any more. */
  const known = $derived(Object.entries(feeds).flatMap(([host, page]) => (fleet.host(host) ? [page] : [])));
  const news = $derived(new Set(known.flatMap((p) => p.new)));

  const entries = $derived(merged(known.flatMap((p) => p.entries), keyOf));
  const sources = $derived.by(() => {
    const all = new Map<string, FeedSource>();
    for (const e of entries) if (!all.has(keyOf(e))) all.set(keyOf(e), { key: keyOf(e), name: nameOf(e), project: projectOf(e) });
    return [...all.values()].sort((a, b) => a.name.localeCompare(b.name));
  });
  const shown = $derived(source ? entries.filter((e) => keyOf(e) === source) : entries);
  const posts = $derived(shown.filter((e) => e.kind === 'feature'));
  const small = $derived(shown.filter((e) => e.kind === 'small'));
  const newPosts = $derived(entries.filter((e) => e.kind === 'feature' && news.has(e.id)).length);

  /** Whose comments are open. */
  let opened = $state<Record<string, boolean>>({});
  const takesComments = (e: FeedEntry) => !!feeds[e.hostId]?.to;
  /** When its latest reply that is new came; 0: it has none. */
  const repliedAt = (e: FeedEntry) => Math.max(0, ...(e.comments ?? []).flatMap((c) => (c.replies ?? []).filter((r) => news.has(r.id)).map((r) => r.at)));
  /** Entries with such a reply, the latest reply first. */
  const answered = $derived(entries.filter(repliedAt).sort((a, b) => repliedAt(b) - repliedAt(a)));
  /** The entry whose project is being chosen. */
  let moving = $state.raw<FeedEntry>();
  const mover = (e: FeedEntry) => (feeds[e.hostId]?.moves && fleet.host(e.hostId)?.online ? () => (moving = e) : undefined);
  /** An entry as it is now. */
  function changed(e: FeedEntry) {
    const list = feeds[e.hostId]?.entries;
    const i = list?.findIndex((x) => x.id === e.id) ?? -1;
    if (i >= 0) list[i] = e;
  }
  /** To the next one that is not open yet. */
  async function showReply() {
    const e = answered.find((e) => !opened[e.id]) ?? answered[0];
    opened[e.id] = true;
    source = '';
    tab = e.kind === 'small' ? 'small' : 'posts';
    await tick();
    document.getElementById(`post-${e.id}`)?.scrollIntoView({ block: 'start' });
  }

  const pageKey = (p: RunningPage) => sourceKey(p, fleet.project(p.hostId, p.projectId));
  const running = $derived(
    listed(fleet.hostList.flatMap((h) => (h.online && pages[h.id]) || [])).filter((p) => !source || pageKey(p) === source),
  );
  const previews = $derived(running.filter((p) => p.kind === 'preview').length);
  /** Of the hosts missing here the ones above say nothing. */
  const unknown = $derived(
    fleet.hostList.flatMap((h) => {
      if (!h.online) return [];
      if (pages[h.id] === null) return [`${h.name} has an older Coocoo and does not tell what runs there.`];
      return pagesFailed[h.id] ? [`${h.name}: ${pagesFailed[h.id]}`] : [];
    }),
  );
  const more = $derived(known.some((p) => p.older > 0));

  const missing = $derived(
    fleet.hostList.flatMap((h) => {
      if (!h.online) return [`${h.name} is offline. ${feeds[h.id] ? 'Its latest news may be missing.' : 'Its news follow once it is back.'}`];
      // Without projects there it lacks nothing.
      if (older[h.id] && Object.values(fleet.projects).some((p) => p.hostId === h.id)) return [`${h.name} has an older Coocoo without the Feed. Its news follow after an update.`];
      if (failed[h.id]) return [`${h.name}: ${failed[h.id]}`];
      return [];
    }),
  );
</script>

{#snippet button(e: FeedEntry)}
  {#if takesComments(e) || e.comments?.length}
    <CommentButton entry={e} open={!!opened[e.id]} {news} line={e.kind === 'small'} onclick={() => (opened[e.id] = !opened[e.id])} />
  {/if}
{/snippet}
{#snippet thread(e: FeedEntry)}
  {#if opened[e.id]}
    <div class="comments"><Comments entry={e} to={feeds[e.hostId]?.to?.[e.id]} able={takesComments(e)} {news} onsent={changed} /></div>
  {/if}
{/snippet}

<div class="scroll">
  <div class="page">
    <header>
      <div class="grow">
        <h1>Feed</h1>
        <p class="faint">
          {#if newPosts}{newPosts} new since your last visit{:else if !answered.length}What is finished in your projects{/if}
          {#if answered.length}{newPosts ? ' · ' : ''}<button class="link" type="button" onclick={showReply}>{answered.length === 1 ? 'New reply to your comment' : 'New replies to your comments'}</button>{/if}
        </p>
      </div>
      <button class="btn sm" type="button" onclick={() => (ui.dialog = { kind: 'feed' })}><Settings size={13} /> Config</button>
    </header>

    {#if sources.length > 1}
      <div class="filter" role="group" aria-label="Project">
        <button type="button" aria-pressed={!source} onclick={() => (source = '')}>All projects</button>
        {#each sources as s (s.key)}
          <button type="button" aria-pressed={source === s.key} onclick={() => (source = source === s.key ? '' : s.key)}><ProjectMark project={s.project} size={14} />{s.name}</button>
        {/each}
      </div>
    {/if}

    {#each missing as text (text)}
      <div class="note"><TriangleAlert size={14} /><span>{text}</span></div>
    {/each}

    <div class="tabs" role="tablist">
      <button type="button" role="tab" aria-selected={tab === 'posts'} onclick={() => (tab = 'posts')}>New <span class="num">{posts.length}</span></button>
      <button type="button" role="tab" aria-selected={tab === 'running'} onclick={() => (tab = 'running')}>Running <span class="num">{previews}</span></button>
      <button type="button" role="tab" aria-selected={tab === 'small'} onclick={() => (tab = 'small')}>Small changes <span class="num">{small.length}</span></button>
    </div>

    <div class="columns" data-tab={tab}>
      <section class="posts" aria-label="New">
        {#each byDay(posts) as { day, entries } (day)}
          <h2>{dayName(day, now.value)}</h2>
          {#each entries as e (e.id)}
            <FeedPost post={e} project={projectOf(e)} name={nameOf(e)} isNew={news.has(e.id)} onmove={mover(e)}>
              {#snippet comments()}{@render button(e)}{@render thread(e)}{/snippet}
            </FeedPost>
          {/each}
        {:else}
          <p class="empty">{known.length ? 'Nothing here yet. When something is finished, it stands here.' : ''}</p>
        {/each}
      </section>
      <div class="side">
        <aside class="running" aria-label="Running">
          <h2>Running now</h2>
          {#if Object.keys(pages).length || unknown.length}
            <RunningPages pages={running} />
          {:else}
            <span class="spinner"></span>
          {/if}
          {#each unknown as text (text)}<p class="faint unknown">{text}</p>{/each}
        </aside>
        <aside class="small" aria-label="Small changes">
          <h2>Small changes</h2>
          <SmallChanges entries={small} {projectOf} {nameOf} isNew={(e) => news.has(e.id)} onmove={mover} {button} comments={thread} />
        </aside>
      </div>
    </div>
    {#if more}<button class="btn older" type="button" onclick={() => (limit += PAGE)}>Show earlier</button>{/if}
  </div>
</div>

{#if moving}
  <MoveDialog entry={moving} onmoved={changed} onclose={() => (moving = undefined)} />
{/if}

<style>
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    container-type: size;
  }
  .page {
    display: flex;
    flex-direction: column;
    gap: 14px;
    max-width: 1040px;
    margin: 0 auto;
    padding: 20px 24px 64px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  p {
    margin: 2px 0 0;
  }
  h2 {
    margin: 10px 0 -4px;
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font: inherit;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .comments {
    flex: 1 0 100%;
    min-width: 0;
    padding-top: 10px;
    border-top: 1px solid var(--border);
  }
  .small .comments {
    padding: 4px 0 8px;
    border: 0;
  }
  .posts > h2:first-child {
    margin-top: 0;
  }
  .filter {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .filter button {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 11px;
    border: 1px solid var(--border);
    border-radius: 99px;
    background: none;
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 500;
    cursor: pointer;
  }
  .filter button:hover {
    background: var(--bg-hover);
  }
  .filter [aria-pressed='true'] {
    border-color: var(--border-strong);
    background: var(--bg-active);
    color: var(--text);
  }
  .note {
    display: flex;
    gap: 8px;
    padding: 9px 12px;
    border-radius: var(--r);
    background: var(--amber-soft);
    font-size: var(--fs-sm);
  }
  .note :global(svg) {
    flex: none;
    margin-top: 2px;
    color: var(--amber);
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 320px;
    align-items: start;
    gap: 28px;
  }
  .posts {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }
  .side {
    position: sticky;
    top: 20px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    max-height: calc(100cqh - 40px);
    overflow-y: auto;
  }
  .unknown {
    margin-top: 10px;
    font-size: var(--fs-sm);
  }
  aside {
    flex: none;
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
  }
  aside h2 {
    margin: 0 0 12px;
    color: var(--text);
    font-size: var(--fs-lg);
  }
  .tabs {
    display: none;
  }
  .empty {
    padding: 18px 0;
    color: var(--text-2);
    text-align: center;
  }
  .older {
    align-self: center;
  }
  @container (max-width: 860px) {
    .page {
      max-width: 660px;
    }
    .tabs {
      display: grid;
      grid-template-columns: 1fr 1.1fr 1.5fr;
      gap: 3px;
      padding: 3px;
      border-radius: var(--r-lg);
      background: var(--bg-2);
    }
    .tabs button {
      height: 34px;
      border: 0;
      border-radius: var(--r);
      background: none;
      color: var(--text-2);
      font-weight: 500;
      cursor: pointer;
    }
    .tabs [aria-selected='true'] {
      background: var(--bg);
      box-shadow: 0 0 0 1px var(--border-strong);
      color: var(--text);
    }
    .tabs .num {
      color: var(--text-3);
    }
    .columns {
      grid-template-columns: minmax(0, 1fr);
    }
    .columns:not([data-tab='posts']) .posts,
    .columns:not([data-tab='running']) .running,
    .columns:not([data-tab='small']) .small {
      display: none;
    }
    .side {
      position: static;
      max-height: none;
      overflow: visible;
    }
    aside h2 {
      display: none;
    }
  }
  @container (max-width: 640px) {
    .page {
      padding: 14px 10px 48px;
      gap: 12px;
    }
    .filter {
      flex-wrap: nowrap;
      margin: 0 -10px;
      padding: 0 10px;
      overflow-x: auto;
      scrollbar-width: none;
    }
    .filter button {
      height: 34px;
    }
    aside {
      padding: 14px;
    }
  }
</style>
