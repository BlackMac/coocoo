<script lang="ts" module>
  import type { ImproverPost } from '../lib/protocol';

  export const KINDS: Record<ImproverPost['kind'], string> = { finding: 'Noticed', order: 'Arranged', result: 'Result', question: 'Question for you' };
</script>

<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { foreignImages } from '../lib/foreignImages';
  import { dateTime } from '../lib/format';
  import { renderMarkdown } from '../lib/markdown';
  import { ThumbsDown, ThumbsUp } from '../lib/icons';

  // One post of the Improver. Its texts are an agent's: shown as text, `details` as sanitized Markdown.
  let {
    post,
    isNew,
    earlier,
    problem,
    onearlier,
    onreact,
    onrule,
    deciding,
    onorder,
    demo,
  }: {
    post: ImproverPost;
    isNew?: boolean;
    /** The post it goes on with. */
    earlier?: { id: string; title: string };
    /** Why the reaction was not kept. */
    problem?: string;
    onearlier?: (id: string) => void;
    /** Absent: it cannot be changed now. */
    onreact?: (reaction: 'more' | 'less') => void;
    /** The user's word on the rule it proposes. Absent: it cannot be given now. */
    onrule?: (accept: boolean) => void;
    deciding?: boolean;
    onorder?: () => void;
    /** Shown in the introduction: not a post of the feed, so nothing can be done with it. */
    demo?: { label?: string; where: string };
  } = $props();

  const time = $derived(new Date(post.at).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }));
  const where = $derived.by(() => {
    const p = post.place;
    if (!p) return '';
    const host = p.hostId ? (fleet.host(p.hostId)?.name ?? p.hostName) : p.projectName ? '' : 'all hosts';
    return [host, p.projectName].filter(Boolean).join(' · ');
  });
</script>

<!-- `--len`: the value fills its side without breaking. -->
{#snippet side(name: string, caption: string, value: string)}
  <div class="side {name}">
    {#if caption}<small>{caption}</small>{/if}
    <span class="number" style:--len={Math.max(value.length, 1)}>{value}</span>
  </div>
{/snippet}

<article class={post.kind} id="post-{post.id}">
  <p class="meta">
    {#if isNew}<span class="new">New</span>{/if}
    {#if demo?.label}<span class="sample">{demo.label}</span>{/if}
    <span class="kind">{KINDS[post.kind]}</span>
    {#if !demo}<time datetime={new Date(post.at).toISOString()}>{time}</time>{/if}
    {#if demo?.where ?? where}<span class="where">{demo?.where ?? where}</span>{/if}
  </p>
  <h3 tabindex="-1">{post.title}</h3>
  {#if post.follows}
    {#if earlier}
      <button class="earlier" type="button" onclick={() => onearlier?.(earlier.id)}>Goes on with “{earlier.title}”</button>
    {:else}
      <p class="earlier gone">Goes on with an earlier post that is no longer here</p>
    {/if}
  {/if}
  {#if post.metric}
    <figure class="metric" class:compare={!!post.metric.before}>
      {#if post.metric.before}{@render side('was', 'before', post.metric.before)}{/if}
      {@render side('now', post.metric.before ? 'now' : '', post.metric.value)}
      <figcaption>{post.metric.label}</figcaption>
    </figure>
  {/if}
  <p class="text">{post.text}</p>
  {#if post.rule}
    {@const { text, state, decidedAt } = post.rule}
    <section class="rule" aria-label="Proposed rule">
      <p class="hint">
        {#if state === 'proposed'}Every agent would get exactly this with its instructions:
        {:else if state === 'accepted'}In force{decidedAt ? ` since ${dateTime(decidedAt)}` : ''}. Every agent gets this with its instructions:
        {:else if state === 'declined'}You declined this rule:
        {:else}No longer in force{decidedAt ? ` since ${dateTime(decidedAt)}` : ''}:{/if}
      </p>
      <blockquote>{text}</blockquote>
      <div class="acts">
        {#if state === 'accepted'}
          <button class="btn sm" type="button" disabled={!onrule || deciding} onclick={() => onrule?.(false)}>End this rule</button>
        {:else}
          <button class="btn sm" class:primary={state === 'proposed'} type="button" disabled={!onrule || deciding} onclick={() => onrule?.(true)}>
            {state === 'proposed' ? 'Accept rule' : 'Accept after all'}
          </button>
          {#if state === 'proposed'}<button class="btn sm" type="button" disabled={!onrule || deciding} onclick={() => onrule?.(false)}>Decline</button>{/if}
        {/if}
      </div>
      {#if state === 'proposed' || state === 'accepted'}
        <p class="hint">For Coocoo's agents on all linked hosts, from their next start, while the Improver is on. It is written into no file of yours, and you can end it here or in Config.</p>
      {/if}
    </section>
  {/if}
  {#if post.details}
    {@const html = renderMarkdown(post.details)}
    <details>
      <summary>Details</summary>
      <div class="md" use:foreignImages={{ html, of: post.id }}>{@html html}</div>
    </details>
  {/if}
  {#if !demo}
    <div class="acts">
      <button class="btn sm" type="button" aria-pressed={post.reaction === 'more'} disabled={!onreact} onclick={() => onreact?.('more')}><ThumbsUp size={13} /> More of this</button>
      <button class="btn sm" type="button" aria-pressed={post.reaction === 'less'} disabled={!onreact} onclick={() => onreact?.('less')}><ThumbsDown size={13} /> Less of this</button>
      <button class="btn ghost sm" type="button" onclick={onorder}>Give an order about this</button>
    </div>
  {/if}
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
</article>

<style>
  article {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
    scroll-margin-top: 12px;
    overflow-wrap: anywhere;
    --tone: var(--blue);
    --soft: var(--blue-soft);
  }
  .order {
    --tone: var(--amber);
    --soft: var(--amber-soft);
  }
  .result {
    --tone: var(--green);
    --soft: var(--green-soft);
  }
  .question {
    --tone: var(--violet);
    --soft: var(--violet-soft);
  }
  p,
  h3,
  figure {
    margin: 0;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 8px;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .kind {
    color: var(--text);
    font-weight: 500;
  }
  .kind::before {
    content: '';
    display: inline-block;
    width: 8px;
    height: 8px;
    margin-right: 6px;
    border-radius: 2px;
    background: var(--tone);
  }
  .new {
    padding: 0 6px;
    border-radius: 99px;
    background: var(--accent);
    color: var(--accent-fg);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  .sample {
    padding: 0 7px;
    border-radius: 99px;
    background: var(--amber-soft);
    color: var(--text);
    font-weight: 600;
  }
  h3 {
    font-size: 17px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.01em;
    text-wrap: balance;
  }
  h3:focus {
    outline: none;
  }
  .earlier {
    align-self: flex-start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font: inherit;
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .earlier:hover:not(.gone) {
    text-decoration: underline;
  }
  .gone {
    color: var(--text-3);
    cursor: default;
  }
  .metric {
    display: grid;
    border-radius: var(--r);
    background: var(--soft);
    overflow: hidden;
  }
  .compare {
    grid-template-columns: 2fr 3fr;
  }
  .side {
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    min-width: 0;
    padding: 12px 14px 2px;
  }
  .side small {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .was {
    grid-row: 1 / 3;
    padding-bottom: 12px;
    background: var(--soft);
    color: var(--text-2);
  }
  .number {
    font-size: clamp(16px, calc(100cqi / (var(--len) * 0.62)), var(--max, 48px));
    font-weight: 650;
    line-height: 1.15;
    letter-spacing: -0.02em;
    font-variant-numeric: tabular-nums;
  }
  .was .number {
    --max: 26px;
  }
  figcaption {
    padding: 0 14px 12px;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .compare figcaption {
    grid-column: 2;
  }
  .text {
    font-size: 14px;
    line-height: 1.5;
    white-space: pre-line;
  }
  .rule {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px 14px;
    border-radius: var(--r);
    background: var(--soft);
  }
  .rule .hint {
    color: var(--text-2);
  }
  blockquote {
    margin: 0;
    padding-left: 10px;
    border-left: 2px solid var(--tone);
    line-height: 1.5;
    white-space: pre-line;
  }
  summary {
    width: fit-content;
    color: var(--accent-text);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .md {
    margin-top: 8px;
    color: var(--text-2);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 2px;
  }
  .btn[aria-pressed='true'] {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .problem {
    color: var(--red);
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    .acts .btn {
      height: 36px;
    }
    summary,
    button.earlier {
      padding: 6px 0;
    }
  }
</style>
