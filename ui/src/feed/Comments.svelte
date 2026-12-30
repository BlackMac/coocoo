<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { dateTime } from '../lib/format';
  import type { AgentRef, FeedEntry } from '../lib/protocol';
  import { href } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import { CircleAlert, Send } from '../lib/icons';
  import { keepDraft, newKey, readDraft } from './feed';

  // What the user said about an entry and what the agents answered: plain text, both of it.
  let {
    entry,
    to,
    able,
    news,
    onsent,
  }: {
    entry: FeedEntry;
    /** Who gets the next one; nobody is there without it. */
    to: AgentRef | undefined;
    /** Its host takes comments. */
    able: boolean;
    /** Ids of what is new, replies among them. */
    news: Set<string>;
    onsent: (entry: FeedEntry) => void;
  } = $props();

  const saved = untrack(() => readDraft(entry.id));
  let text = $state(saved?.text ?? '');
  let key = $state(saved?.key ?? newKey());
  let busy = $state(false);
  let problem = $state('');
  let form = $state<HTMLFormElement>();
  let field = $state<HTMLTextAreaElement>();

  const comments = $derived(entry.comments ?? []);
  const online = $derived(!!fleet.host(entry.hostId)?.online);
  const project = $derived(fleet.project(entry.hostId, entry.projectId));
  const leads = $derived(fleet.coordinator(entry.hostId, entry.projectId)?.agentId === to?.id);
  const agentOf = (a: AgentRef) => fleet.agent(a.hostId ?? entry.hostId, a.id);
  const nameOf = (a: AgentRef) => {
    const agent = agentOf(a);
    return agent ? fleet.nameOf(agent) : a.title;
  };

  function typed() {
    // Another text is another comment, also when the one before did arrive.
    key = newKey();
    keepDraft(entry.id, { text, key });
  }
  function clear() {
    text = problem = '';
    key = newKey();
    keepDraft(entry.id, undefined);
  }
  // It arrived although the connection was lost before the host could say so.
  $effect(() => {
    if (comments.some((c) => c.id === key)) untrack(clear);
  });

  onMount(() => {
    // Whoever opens a thread wants to read it first: no keyboard over it.
    if (!comments.length || matchMedia('(pointer: fine)').matches) void tick().then(() => field?.focus({ preventScroll: true }));
    // The keyboard sliding in shrinks the page: field and button stay above it.
    const reveal = () => form?.contains(document.activeElement) && form.scrollIntoView({ block: 'nearest' });
    reveal();
    window.visualViewport?.addEventListener('resize', reveal);
    return () => window.visualViewport?.removeEventListener('resize', reveal);
  });

  async function post(text: string, key: string) {
    if (busy) return;
    busy = true;
    problem = '';
    try {
      onsent(await fleet.call('feed.comment', { id: entry.id, text, key }, entry.hostId));
      return true;
    } catch (err) {
      problem = `Not sent: ${err instanceof Error ? err.message : err}`;
    } finally {
      busy = false;
    }
  }
  async function send(e?: SubmitEvent) {
    e?.preventDefault();
    if (text.trim() && to && online && (await post(text.trim(), key))) clear();
  }
</script>

{#snippet who(a: AgentRef, at: number, label = '')}
  {#if agentOf(a)}<a href={href({ name: 'agent', host: a.hostId ?? entry.hostId, id: a.id, at })} title="Open its chat">{label || nameOf(a)}</a>{:else}{label || nameOf(a)}{/if}
{/snippet}

<section aria-label="Comments">
  {#if comments.length}
    <ol>
      {#each comments as c (c.id)}
        <li>
          <p class="meta"><b>You</b> <time datetime={new Date(c.at).toISOString()}>{dateTime(c.at)}</time></p>
          <p class="text">{c.text}</p>
          {#if c.undelivered}
            <p class="problem"><CircleAlert size={13} />Not delivered: nobody was there to take it.
              {#if to && online && !c.to.hostId}<button class="link" type="button" disabled={busy} onclick={() => post(c.text, c.id)}>Send again</button>{/if}
            </p>
          {/if}
          {#each c.replies ?? [] as r (r.id)}
            <div class="reply">
              <p class="meta">
                <b>{@render who(r.by, r.at)}</b> <time datetime={new Date(r.at).toISOString()}>{dateTime(r.at)}</time>
                {#if news.has(r.id)}<span class="new">New</span>{/if}
              </p>
              <p class="text">{r.text}</p>
            </div>
          {:else}
            {#if !c.undelivered}<p class="meta sent">Sent to {@render who(c.to, c.at)}</p>{/if}
          {/each}
        </li>
      {/each}
    </ol>
  {/if}

  {#if able}
    {#if to || text}
      <form bind:this={form} onsubmit={send}>
        <textarea
          class="textarea"
          rows="2"
          bind:this={field}
          bind:value={text}
          readonly={busy}
          maxlength="4000"
          placeholder={comments.length ? 'Another comment' : 'What do you think of it?'}
          aria-label="Comment on “{entry.title}”"
          oninput={typed}
          onkeydown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              void send();
            }
          }}
        ></textarea>
        <div class="row">
          <span class="hint">
            {#if !online}{fleet.host(entry.hostId)?.name ?? 'Its host'} is offline. What you write stays here.
            {:else if to}Goes to {nameOf(to)}{leads ? '' : ', who wrote this'}.{/if}
          </span>
          <button class="btn primary" type="submit" disabled={!text.trim() || busy || !to || !online}>
            {#if busy}<span class="spinner"></span>{:else}<Send size={13} />{/if} Send
          </button>
        </div>
      </form>
    {/if}
    {#if !to}
      <div class="nobody">
        <span>Nobody can take a comment here: {project?.name ?? entry.projectName} has no coordinator, and the agent that wrote this is gone.</span>
        {#if project && online && fleet.coordinatorsSupported(entry.hostId)}
          <button class="btn" type="button" onclick={() => (ui.dialog = { kind: 'coordinator', hostId: entry.hostId, projectId: entry.projectId })}>Set up a coordinator</button>
        {/if}
      </div>
    {/if}
    {#if problem}<p class="problem" role="alert"><CircleAlert size={13} />{problem}</p>{/if}
  {/if}
</section>

<style>
  section,
  form {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  ol {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  p {
    margin: 0;
  }
  .text {
    line-height: 1.5;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  .meta {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .meta b {
    color: var(--text);
    font-weight: 600;
  }
  .meta a:hover {
    text-decoration: underline;
  }
  .sent {
    margin-top: 2px;
  }
  .sent a {
    color: var(--text);
  }
  .reply {
    margin-top: 8px;
    padding-left: 12px;
    border-left: 2px solid var(--border-strong);
  }
  .new {
    margin-left: 4px;
    padding: 0 7px;
    border-radius: 99px;
    background: var(--accent);
    color: var(--accent-fg);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  form {
    scroll-margin: 12px;
  }
  ol + form {
    margin-top: 6px;
  }
  .row,
  .nobody {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: var(--fs-sm);
  }
  .hint {
    flex: 1;
    min-width: 0;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .nobody {
    flex-wrap: wrap;
    color: var(--text-2);
  }
  .problem {
    color: var(--red);
    font-size: var(--fs-sm);
  }
  .problem :global(svg) {
    margin-right: 5px;
    vertical-align: -2px;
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
  @media (max-width: 640px) {
    /* Smaller, and phones zoom into the field. */
    .textarea {
      font-size: 16px;
    }
    .btn {
      height: 40px;
      padding: 0 14px;
    }
    .link {
      padding: 8px 4px;
    }
  }
</style>
