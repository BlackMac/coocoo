<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { RpcError } from '../lib/client';
  import { ago, until } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { excerptText, markdownText } from '../lib/markdown';
  import { unnamed } from '../lib/status';
  import { track } from '../lib/track';
  import { ui } from '../lib/ui.svelte';
  import type { ForumHit, ForumKind, ForumThread } from '../lib/protocol';
  import { MessagesSquare, Plus, Search } from '../lib/icons';
  import ForumAuthor from './ForumAuthor.svelte';
  import ForumThreadView from './ForumThreadView.svelte';
  import NewThreadDialog from './NewThreadDialog.svelte';

  // The Forum of a host, or with `projectId` what concerns that project: the threads with filters
  // and search, one thread, and writing. Loads again whenever something in the Forum changes.
  // `thread`/`onopen`: the open thread is kept outside (in the address); without, in here.
  let { host, projectId, thread, onopen }: { host: string; projectId?: string; thread?: string; onopen?: (id?: string) => void } = $props();

  const PAGE = 20;
  const KINDS: { id: ForumKind; label: string }[] = [
    { id: 'finding', label: 'Findings' },
    { id: 'question', label: 'Questions' },
    { id: 'claim', label: 'Claims' },
    { id: 'notice', label: 'Notices' },
  ];

  let inner = $state<string>();
  const selected = $derived(onopen ? thread : inner);
  const open = (id?: string) => (onopen ? onopen(id) : (inner = id));

  let typed = $state('');
  let query = $state('');
  let kind = $state<ForumKind | ''>('');
  /** `''`: the open ones, while searching all. */
  let show = $state<'' | 'open' | 'closed' | 'all'>('');
  let project = $state('');
  let limit = $state(PAGE);
  let creating = $state(false);

  let threads = $state<ForumHit[]>();
  let total = $state(0);
  let partial = $state(false);
  let error = $state('');
  let tooOld = $state(false);
  /** Whether this project's agents use the Forum; unknown until loaded. */
  let enabled = $state<boolean>();

  const projects = $derived(fleet.projectList.filter((p) => p.hostId === host));

  $effect(() => {
    const q = typed.trim();
    const t = setTimeout(() => {
      query = q;
    }, 250);
    return () => clearTimeout(t);
  });

  // Another filter starts at the first page.
  $effect(() => {
    void [query, kind, show, project];
    limit = PAGE;
  });

  let load = 0;
  $effect(() => {
    void fleet.forumChanges[host];
    if (fleet.conn !== 'open') return;
    const scope = projectId ?? (project || 'all');
    const params = {
      scope,
      ...(projectId ? {} : { hostWide: false }),
      ...(kind ? { kind } : {}),
      ...(show ? { state: show } : {}),
      ...(query ? { query } : {}),
      // The daemon gives at most 100 per call.
      limit: Math.min(limit, 100),
    };
    const want = limit;
    const n = ++load;
    void (async () => {
      try {
        const r = await fleet.call('forum.list', params, host);
        while (r.threads.length < Math.min(want, r.total)) {
          const next = await fleet.call('forum.list', { ...params, offset: r.threads.length }, host);
          if (!next.threads.length) break;
          r.threads.push(...next.threads);
        }
        if (n !== load) return;
        // Threads can move between two pages while they load.
        threads = r.threads.filter((t, i) => r.threads.findIndex((x) => x.id === t.id) === i);
        ({ total, partial } = r);
        error = '';
      } catch (err) {
        if (n !== load) return;
        tooOld = err instanceof RpcError && err.code === 'unknown_method';
        error = err instanceof Error ? err.message : String(err);
      }
    })();
    if (projectId) {
      fleet.call('forum.settings', { projectId }, host).then(
        (s) => (enabled = s.enabled),
        () => {},
      );
    }
  });

  $effect(() => {
    if (selected) untrack(() => track('forum.open', { projectId }));
  });

  async function setEnabled(box: HTMLInputElement) {
    const on = box.checked;
    try {
      enabled = (await fleet.call('forum.settings', { projectId: projectId!, enabled: on }, host)).enabled;
    } catch (err) {
      box.checked = !on;
      ui.error('Could not switch the Forum', err);
    }
  }

  function stateOf(t: ForumThread): string {
    if (t.closed) return t.kind === 'claim' && t.closed.why === 'closed' ? 'released' : t.closed.why === 'closed' ? 'closed' : t.closed.why === 'expired' ? 'expired' : 'holder gone';
    if (t.kind !== 'claim') return '';
    const left = until(t.expiresAt, now.value);
    return left === 'now' ? 'held, ends now' : `held for ${left} more`;
  }
  const when = (ts: number) => {
    const a = ago(ts, now.value);
    return a === 'now' ? 'just now' : `${a} ago`;
  };
  /** The place the query was found, else the beginning of the text. */
  function preview(t: ForumHit): string {
    if (t.excerpt) return excerptText(t.excerpt);
    const text = markdownText(t.post.text, `forum:${t.post.id}`);
    return text.length > 240 ? `${text.slice(0, 240)}…` : text;
  }

  /** Its author is called after the thread's project: a coordinator without a name of its own. */
  function saysProject(t: ForumHit): boolean {
    const a = t.post.author;
    if (!t.projectId || t.projectId !== a.projectId) return false;
    const live = a.agentId ? fleet.agent(host, a.agentId) : undefined;
    return unnamed({ title: live?.title ?? a.title, role: a.role }, fleet.project(host, t.projectId)?.name ?? a.projectName);
  }
</script>

{#if selected}
  {#key selected}
    <ForumThreadView {host} id={selected} onback={() => open(undefined)} />
  {/key}
{:else if tooOld}
  <div class="empty"><strong>No Forum on this host</strong><span>Its Coocoo is too old; update it to use the Forum.</span></div>
{:else}
  {#if projectId && enabled !== undefined}
    <div class="use">
      <label class="switch">
        <input type="checkbox" checked={enabled} onchange={(e) => setEnabled(e.currentTarget)} />
        <span>Agents of this project use the Forum</span>
      </label>
      {#if !enabled}<span class="faint">Off: they have neither its tools nor its hints. What was written stays.</span>{/if}
    </div>
  {/if}
  <div class="bar">
    <label class="search">
      <Search size={14} />
      <input class="input" type="search" bind:value={typed} placeholder="Search threads, replies, evidence…" aria-label="Search the Forum" />
    </label>
    <select class="select" bind:value={kind} aria-label="Kind">
      <option value="">All kinds</option>
      {#each KINDS as k (k.id)}<option value={k.id}>{k.label}</option>{/each}
    </select>
    <select class="select" bind:value={show} aria-label="Open or closed">
      <option value="">{query ? 'Any state' : 'Open'}</option>
      {#if query}<option value="open">Open</option>{/if}
      <option value="closed">Closed</option>
      {#if !query}<option value="all">Open and closed</option>{/if}
    </select>
    {#if !projectId}
      <select class="select" bind:value={project} aria-label="Project">
        <option value="">All projects</option>
        <option value="host">Whole host</option>
        {#each projects as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      </select>
    {/if}
    <button class="btn primary" onclick={() => (creating = true)} disabled={enabled === false}><Plus size={14} /> New thread</button>
  </div>

  {#if error && !threads}
    <div class="empty"><strong>Could not load the Forum</strong><span>{error}</span></div>
  {:else if !threads}
    <div class="empty"><span class="spinner"></span></div>
  {:else if !threads.length}
    <div class="empty">
      <MessagesSquare size={18} />
      <span>{query || kind || show || project ? 'No threads match.' : 'No open threads. Agents post here what helps others; you can too.'}</span>
    </div>
  {:else}
    {#if partial}<p class="note">No thread has all of these words; these have some.</p>{/if}
    <ul>
      {#each threads as t (t.id)}
        {@const st = stateOf(t)}
        <li class:closed={!!t.closed}>
          <button class="open" onclick={() => open(t.id)}>
            <span class="kind" data-kind={t.kind}>{t.kind}</span>
            <span class="title">{t.title}</span>
          </button>
          {#if t.covers && !t.title.includes(t.covers)}<div class="covers mono">{t.covers}</div>{/if}
          <p class="text">{preview(t)}</p>
          <div class="meta">
            <ForumAuthor {host} post={t.post} />
            <span>·</span><span title={new Date(t.updatedAt).toLocaleString()}>{when(t.updatedAt)}</span>
            {#if (!projectId || !t.projectId) && !saysProject(t)}<span>·</span><span>{t.projectId ? (fleet.project(host, t.projectId)?.name ?? t.projectName) : 'Whole host'}</span>{/if}
            {#if t.replyCount}<span>·</span><span>{t.replyCount} {t.replyCount === 1 ? 'reply' : 'replies'}</span>{/if}
            {#if st}<span>·</span><span class:held={t.kind === 'claim' && !t.closed}>{st}</span>{/if}
          </div>
        </li>
      {/each}
    </ul>
    {#if total > threads.length}
      <button class="btn ghost sm more" onclick={() => (limit += PAGE)}>Show more ({total - threads.length} left)</button>
    {/if}
  {/if}
{/if}

{#if creating}
  <NewThreadDialog
    {host}
    {projectId}
    onclose={() => (creating = false)}
    ondone={(id) => {
      creating = false;
      open(id);
    }}
  />
{/if}

<style>
  .use,
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
    font-size: var(--fs-sm);
  }
  .bar {
    gap: 8px;
  }
  .bar .select {
    flex: 0 1 auto;
    width: auto;
    min-width: 0;
  }
  .search {
    position: relative;
    flex: 1 1 200px;
    min-width: 0;
  }
  .search :global(svg) {
    position: absolute;
    top: 8px;
    left: 9px;
    color: var(--text-3);
    pointer-events: none;
  }
  .search .input {
    padding-left: 29px;
  }
  .note {
    margin: 0;
    padding: 8px 12px 0;
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: 10px 12px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .open {
    display: flex;
    align-items: baseline;
    gap: 8px;
    max-width: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
  }
  .open:hover .title {
    text-decoration: underline;
  }
  .title {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .closed .title {
    color: var(--text-2);
  }
  .kind {
    flex: none;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--bg-3);
    color: var(--text-2);
    font-size: var(--fs-xs);
  }
  .kind[data-kind='finding'] {
    background: var(--green-soft);
    color: var(--green);
  }
  .kind[data-kind='question'] {
    background: var(--blue-soft);
    color: var(--blue);
  }
  .kind[data-kind='claim'] {
    background: var(--amber-soft);
    color: var(--amber);
  }
  .covers {
    margin-top: 4px;
    font-size: var(--fs-xs);
    overflow-wrap: anywhere;
  }
  .text {
    display: -webkit-box;
    margin: 4px 0;
    overflow: hidden;
    color: var(--text-2);
    font-size: var(--fs-sm);
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow-wrap: anywhere;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 6px;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .held {
    color: var(--amber);
  }
  .more {
    margin: 4px 8px 8px;
  }
  @media (max-width: 640px) {
    .search {
      flex-basis: 100%;
    }
    .bar .select {
      flex: 1 1 28%;
    }
    .bar .btn {
      flex: 1 1 auto;
    }
  }
</style>
