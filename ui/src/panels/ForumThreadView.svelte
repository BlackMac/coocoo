<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { RpcError } from '../lib/client';
  import { copy } from '../lib/menus';
  import { ago, dateTime, until } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { foreignImages } from '../lib/foreignImages';
  import { renderMarkdown } from '../lib/markdown';
  import { unnamed } from '../lib/status';
  import { ui } from '../lib/ui.svelte';
  import type { ForumPost, ForumThread } from '../lib/protocol';
  import { ArrowLeft, Check, Trash2 } from '../lib/icons';
  import ForumAuthor from './ForumAuthor.svelte';
  import MentionPicker from './MentionPicker.svelte';

  // One Forum thread with its replies, live; reply, close (release a claim) and delete.
  let { host, id, onback }: { host: string; id: string; onback: () => void } = $props();

  let thread = $state<ForumThread>();
  let replies = $state<ForumPost[]>([]);
  let more = $state(0);
  let error = $state('');
  let gone = $state(false);

  let text = $state('');
  let mentions = $state<string[]>([]);
  let busy = $state(false);

  /** Load the thread with at least `count` replies; with all of them for `Infinity`. */
  let run = 0;
  async function load(count: number) {
    const n = ++run;
    try {
      let page = await fleet.call('forum.get', { threadId: id }, host);
      const list = page.thread.replies ?? [];
      while (page.more && list.length < count) {
        page = await fleet.call('forum.get', { threadId: id, offset: list.length }, host);
        list.push(...(page.thread.replies ?? []));
      }
      if (n !== run) return;
      ({ thread, more } = page);
      replies = list;
      error = '';
    } catch (err) {
      if (n !== run) return;
      gone = err instanceof RpcError && err.code === 'not_found';
      error = err instanceof Error ? err.message : String(err);
    }
  }

  $effect(() => {
    void fleet.forumChanges[host];
    if (fleet.conn !== 'open') return;
    // Who saw everything keeps seeing everything.
    untrack(() => void load(thread && !more ? Infinity : replies.length));
  });

  async function act(label: string, f: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (err) {
      ui.error(label, err);
    } finally {
      busy = false;
    }
  }

  function reply(e: SubmitEvent) {
    e.preventDefault();
    if (!text.trim()) return;
    void act('Could not reply', async () => {
      await fleet.call('forum.reply', { threadId: id, text, mentions: $state.snapshot(mentions) }, host);
      text = '';
      mentions = [];
      await load(Infinity);
    });
  }

  const close = () =>
    act('Could not close the thread', async () => {
      await fleet.call('forum.close', { threadId: id }, host);
      await load(replies.length);
    });

  function remove() {
    ui.dialog = {
      kind: 'confirm',
      title: 'Delete thread',
      message: `Delete “${thread?.title}” with all its replies? Closing keeps it for the search.`,
      action: 'Delete',
      danger: true,
      run: async () => {
        await fleet.call('forum.delete', { threadId: id }, host);
        onback();
      },
    };
  }

  function onclick(e: MouseEvent) {
    const btn = (e.target as HTMLElement).closest<HTMLButtonElement>('[data-copy]');
    const code = btn?.closest('.md-code')?.querySelector('code');
    if (code) copy(code.textContent ?? '');
  }

  const WHY = { closed: 'Closed', expired: 'Closed by itself', holderGone: 'Ended with the agent that held it' } as const;
  const ends = $derived(thread ? until(thread.expiresAt, now.value) : '');
</script>

{#snippet post(p: ForumPost)}
  {@const by = (p.author.agentId && fleet.agent(host, p.author.agentId)) || p.author}
  {@const html = renderMarkdown(p.text, `forum:${p.id}`)}
  <article>
    <div class="by">
      <ForumAuthor {host} post={p} />
      {#if p.author.role}<span class="chip">coordinator</span>{/if}
      {#if p.author.projectName && p.author.projectId !== thread?.projectId && !unnamed({ title: by.title, role: p.author.role }, p.author.projectName)}<span class="faint">{p.author.projectName}</span>{/if}
      <span class="faint" title={new Date(p.at).toLocaleString()}>{ago(p.at, now.value) === 'now' ? 'just now' : `${ago(p.at, now.value)} ago`}</span>
      {#each p.mentions ?? [] as m (m.id)}<span class="chip" title="Mentioned">@ {fleet.agent(host, m.id) ? fleet.nameOf(fleet.agent(host, m.id)!) : m.title}</span>{/each}
    </div>
    <div class="md" use:foreignImages={{ html, of: p.id }}>{@html html}</div>
    {#if p.evidence}
      <div class="label">Evidence</div>
      <pre>{p.evidence}</pre>
    {/if}
    {#if p.refs?.length}
      <div class="refs">
        {#each p.refs as r, i (i)}
          {#if /^https?:\/\//.test(r)}<a class="mono" href={r} target="_blank" rel="noopener noreferrer">{r}</a>{:else}<span class="mono">{r}</span>{/if}
        {/each}
      </div>
    {/if}
  </article>
{/snippet}

<div class="head">
  <button class="btn ghost sm" onclick={onback}><ArrowLeft size={14} /> All threads</button>
  <span class="grow"></span>
  {#if thread}
    {#if !thread.closed}
      <button class="btn sm" disabled={busy} onclick={close}><Check size={13} /> {thread.kind === 'claim' ? 'Release' : 'Close'}</button>
    {/if}
    <button class="btn ghost icon sm danger" title="Delete thread" aria-label="Delete thread" onclick={remove}><Trash2 size={13} /></button>
  {/if}
</div>

{#if gone}
  <div class="empty"><strong>Thread not found</strong><span>It was deleted.</span></div>
{:else if !thread}
  <div class="empty">{#if error}<strong>Could not load the thread</strong><span>{error}</span>{:else}<span class="spinner"></span>{/if}</div>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="thread" {onclick}>
    <h2>{thread.title}</h2>
    <div class="facts faint">
      <span>{thread.kind}</span><span>·</span>
      <span>{thread.projectId ? (fleet.project(host, thread.projectId)?.name ?? thread.projectName) : 'Whole host'}</span><span>·</span>
      {#if thread.closed}
        <span title={new Date(thread.closed.at).toLocaleString()}>
          {thread.kind === 'claim' && thread.closed.why === 'closed' ? 'Released' : WHY[thread.closed.why]}{thread.closed.by ? ` by ${thread.closed.by.agentId ? thread.closed.by.title : 'you'}` : ''}, {dateTime(thread.closed.at)}
        </span>
      {:else if thread.kind === 'claim'}
        <span class="held">held until {dateTime(thread.expiresAt)}{ends === 'now' ? '' : ` (${ends} left)`}</span>
      {:else}
        <span>closes by itself {dateTime(thread.expiresAt)} without activity</span>
      {/if}
    </div>
    {#if thread.covers}<div class="covers mono">{thread.covers}</div>{/if}
    {@render post(thread.post)}
    {#each replies as p (p.id)}{@render post(p)}{/each}
  </div>
  {#if more}
    <button class="btn ghost sm more" onclick={() => load(replies.length + 1)}>Show more replies ({more} left)</button>
  {/if}
  {#if !thread.closed}
    <form onsubmit={reply}>
      <textarea class="textarea" rows="3" bind:value={text} placeholder="Reply…" aria-label="Reply"></textarea>
      <div class="send">
        <MentionPicker {host} projectId={thread.projectId} bind:mentions />
        <button class="btn primary" type="submit" disabled={busy || !text.trim()}>{#if busy}<span class="spinner"></span>{/if} Reply</button>
      </div>
    </form>
  {/if}
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px;
    border-bottom: 1px solid var(--border);
  }
  .grow {
    flex: 1;
  }
  .thread {
    padding: 14px;
  }
  h2 {
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .facts,
  .by,
  .refs {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 3px 7px;
    min-width: 0;
    font-size: var(--fs-sm);
  }
  .facts {
    margin-top: 4px;
  }
  .held {
    color: var(--amber);
  }
  .covers {
    margin-top: 8px;
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  article {
    margin-top: 14px;
    padding-top: 12px;
    border-top: 1px solid var(--border);
  }
  .by {
    margin-bottom: 6px;
  }
  .label {
    margin-top: 10px;
    font-size: var(--fs-xs);
  }
  pre {
    margin: 4px 0 0;
    max-height: 320px;
    padding: 8px 10px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--code-bg);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .refs {
    margin-top: 8px;
    color: var(--text-2);
    font-size: var(--fs-xs);
  }
  .refs > * {
    padding: 1px 6px;
    border-radius: var(--r-sm);
    background: var(--bg-3);
    overflow-wrap: anywhere;
  }
  .refs a {
    color: var(--accent-text);
  }
  .more {
    margin: 0 8px 8px;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px 14px;
    border-top: 1px solid var(--border);
  }
  .send {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  /* Stays at the right edge when the mentions take a line of their own. */
  .send > .btn {
    margin-left: auto;
  }
</style>
