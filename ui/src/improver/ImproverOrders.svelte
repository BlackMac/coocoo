<script lang="ts">
  import { tick } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { dateTime } from '../lib/format';
  import { foreignImages } from '../lib/foreignImages';
  import { renderMarkdown } from '../lib/markdown';
  import { ui } from '../lib/ui.svelte';
  import type { ImproverOrder } from '../lib/protocol';
  import { Send, X } from '../lib/icons';

  // What the user asks the Improver for, and what became of it.
  let {
    host,
    orders,
    more,
    blocked,
    title,
    onpost,
  }: {
    host: string;
    orders: ImproverOrder[];
    /** How many further ones the host has. */
    more: number;
    /** Why no order can be given now. */
    blocked: string;
    /** A post's title, if it is known. */
    title: (post: string) => string | undefined;
    onpost: (id: string) => void;
  } = $props();

  /** What is typed survives a reload, and the Improver being off or away. */
  const DRAFT = 'coocoo.improver.order';
  const DONE_SHOWN = 2;
  const saved = (() => {
    try {
      return JSON.parse(localStorage.getItem(DRAFT) ?? '{}') as { text?: string; post?: { id: string; title: string } };
    } catch {
      return {};
    }
  })();

  let text = $state(saved.text ?? '');
  let post = $state(saved.post);
  let sending = $state(false);
  let problem = $state('');
  let field = $state<HTMLTextAreaElement>();
  let all = $state(false);
  let rest = $state<ImproverOrder[]>([]);

  $effect(() => {
    if (text || post) localStorage.setItem(DRAFT, JSON.stringify({ text, post }));
    else localStorage.removeItem(DRAFT);
  });

  /** Start an order about a post. */
  export async function about(p: { id: string; title: string }) {
    post = { id: p.id, title: p.title };
    await tick();
    field?.scrollIntoView({ block: 'center' });
    field?.focus({ preventScroll: true });
  }

  const known = $derived([...orders, ...rest.filter((o) => !orders.some((x) => x.id === o.id))]);
  const open = $derived(known.filter((o) => !o.doneAt));
  const done = $derived(known.filter((o) => o.doneAt).sort((a, b) => b.doneAt! - a.doneAt!));
  const shown = $derived([...open, ...(all ? done : done.slice(0, DONE_SHOWN))]);
  const hidden = $derived(done.length - (shown.length - open.length) + (rest.length ? 0 : more));

  async function send(e?: SubmitEvent) {
    e?.preventDefault();
    if (!text.trim() || sending || blocked) return;
    sending = true;
    problem = '';
    try {
      await fleet.call('improver.orderAdd', { text: text.trim(), postId: post?.id }, host);
      [text, post] = ['', undefined];
      fleet.improverChanges++;
    } catch (err) {
      problem = `Not sent: ${err instanceof Error ? err.message : err}`;
    } finally {
      sending = false;
    }
  }

  async function showAll() {
    all = true;
    if (!more || rest.length) return;
    try {
      rest = (await fleet.call('improver.orders', { limit: 200 }, host)).orders;
    } catch (err) {
      ui.error('Could not load the earlier orders', err);
    }
  }
</script>

<section>
  <form onsubmit={send}>
    {#if post}
      <div class="about">
        <span class="ellipsis">About “{post.title}”</span>
        <button class="btn ghost icon sm" type="button" title="Not about this post" aria-label="Not about this post" onclick={() => (post = undefined)}><X size={13} /></button>
      </div>
    {/if}
    <textarea
      class="textarea"
      rows={text || post ? 3 : 1}
      bind:this={field}
      bind:value={text}
      maxlength="8000"
      placeholder="Ask the Improver for something"
      aria-label="Order for the Improver"
      onkeydown={(e) => {
        if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
          e.preventDefault();
          void send();
        }
      }}
    ></textarea>
    {#if text || post || blocked}
      <div class="row">
        <span class="hint">{blocked ? `${blocked}${text ? ' What you typed stays here.' : ''}` : 'It starts on it right away.'}</span>
        <button class="btn primary" type="submit" disabled={!text.trim() || sending || !!blocked}>
          {#if sending}<span class="spinner"></span>{:else}<Send size={13} />{/if} Send
        </button>
      </div>
    {/if}
    {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
  </form>

  {#if shown.length}
    <ul>
      {#each shown as o (o.id)}
        {@const state = o.doneAt ? 'done' : o.takenAt ? 'taken' : 'open'}
        <li>
          <div class="head">
            <span class="state" data-state={state}>{state === 'done' ? 'Done' : state === 'taken' ? 'Taken on' : 'Open'}</span>
            <time class="faint">{dateTime(o.doneAt ?? o.takenAt ?? o.at)}</time>
            {#if state === 'open'}<span class="faint">it has not reached the Improver yet</span>{/if}
          </div>
          <p class="what">{o.text}</p>
          {#if o.post}
            {@const name = title(o.post)}
            {#if name}<button class="link" type="button" onclick={() => onpost(o.post!)}>About “{name}”</button>{/if}
          {/if}
          {#if o.answer}
            {@const html = renderMarkdown(o.answer)}
            <div class="md" use:foreignImages={{ html, of: o.id }}>{@html html}</div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if hidden > 0 && !all}
    <button class="link" type="button" onclick={showAll}>Show {hidden} earlier order{hidden === 1 ? '' : 's'}</button>
  {/if}
</section>

<style>
  section,
  form,
  ul {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .textarea {
    resize: vertical;
    min-height: 38px;
  }
  .about,
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-sm);
  }
  .about {
    justify-content: space-between;
    padding: 2px 4px 2px 10px;
    border-radius: var(--r);
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .row .hint {
    flex: 1;
    min-width: 0;
  }
  li {
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    overflow-wrap: anywhere;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 8px;
    font-size: var(--fs-sm);
  }
  .state {
    padding: 0 7px;
    border-radius: 99px;
    background: var(--bg-3);
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  .state[data-state='taken'] {
    background: var(--blue-soft);
    color: var(--blue);
  }
  .state[data-state='done'] {
    background: var(--green-soft);
    color: var(--green);
  }
  .what {
    margin: 6px 0 0;
    white-space: pre-wrap;
  }
  .md {
    margin-top: 6px;
    padding-left: 10px;
    border-left: 2px solid var(--border-strong);
    color: var(--text-2);
  }
  .link {
    align-self: flex-start;
    padding: 4px 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font: inherit;
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .problem {
    margin: 0;
    color: var(--red);
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    /* Smaller, and phones zoom into the field. */
    .textarea {
      font-size: 16px;
    }
    .row .btn {
      height: 36px;
    }
  }
</style>
