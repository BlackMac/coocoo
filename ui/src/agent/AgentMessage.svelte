<script lang="ts">
  import { foreignImages } from '../lib/foreignImages';
  import { heading, tone } from '../lib/fromAgent';
  import { Bot, ChevronRight, CircleAlert, CirclePause, CircleQuestionMark } from '../lib/icons';
  import { renderMarkdown } from '../lib/markdown';
  import type { FromAgent } from '../lib/protocol';
  import { firstLine } from '../lib/quiet';

  // A report or message of another agent, as one line that opens. `open`: what the user chose; else
  // only what may need them is open, and all with `unfolded`. What is folded stays in the page: the browser's
  // search finds it and opens it. `id`: unique in the transcript.
  let {
    from,
    id,
    ts,
    open,
    unfolded,
    ontoggle,
  }: { from: FromAgent; id: string; ts: number; open?: boolean; unfolded: boolean; ontoggle: (open: boolean) => void } = $props();

  const uid = $props.id();
  const how = $derived(tone(from));
  const text = $derived(from.text ?? '');
  const shown = $derived(!!text && (open ?? (unfolded || how !== 'plain')));
  const html = $derived(text ? renderMarkdown(text, `${id}:${text.length}`) : '');
  const line = $derived(shown ? '' : firstLine(text));
  /** Opened by itself, a long text shows its beginning. */
  const long = $derived(text.length > 900 || text.split('\n').length > 12);
  let whole = $state(false);
  const cut = $derived(long && open === undefined && !whole);
</script>

{#snippet head()}
  {#if how === 'error'}<CircleAlert size={16} />{:else if how === 'question'}<CircleQuestionMark size={16} />{:else if how === 'stopped'}<CirclePause size={16} />{:else}<Bot size={16} />{/if}
  <span class="what">
    <span class="title">{heading(from)}</span>
    <span class="state"><time datetime={new Date(ts).toISOString()}>{new Date(ts).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time>{#if line}{' · '}{line}{/if}</span>
  </span>
{/snippet}

<div class="msg {how}" class:open={shown}>
  {#if text}
    <button class="head" aria-expanded={shown} aria-controls={uid} onclick={() => ontoggle(!shown)}>
      {@render head()}
      <span class="chevron"><ChevronRight size={16} /></span>
    </button>
    <div class="body" id={uid} hidden={shown ? undefined : 'until-found'} onbeforematch={() => ontoggle(true)}>
      <div class="md" class:cut use:foreignImages={{ html, of: id }}>{@html html}</div>
      {#if cut}<button class="more" onclick={() => (whole = true)}>Show more</button>{/if}
    </div>
  {:else}
    <div class="head">{@render head()}</div>
  {/if}
</div>

<style>
  .msg {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
  }
  .error {
    --tone: var(--red);
  }
  .question,
  .stopped {
    --tone: var(--amber);
  }
  .msg:not(.plain) {
    border-color: color-mix(in srgb, var(--tone) 45%, var(--border));
    background: color-mix(in srgb, var(--tone) 6%, var(--bg-1));
  }
  .head {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 44px;
    padding: 8px 14px;
    border: 0;
    border-radius: var(--r-lg);
    background: transparent;
    text-align: left;
  }
  button.head {
    cursor: pointer;
  }
  button.head:hover {
    background: var(--bg-hover);
  }
  .head > :global(svg),
  .chevron {
    flex: none;
    color: var(--text-3);
  }
  .msg:not(.plain) .head > :global(svg) {
    color: var(--tone);
  }
  .chevron {
    display: grid;
    transition: transform var(--t-fast) var(--ease);
  }
  .open .chevron {
    transform: rotate(90deg);
  }
  .what {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .title {
    overflow-wrap: anywhere;
  }
  .state {
    overflow: hidden;
    color: var(--text-2);
    font-size: var(--fs-sm);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .body:not([hidden]) {
    padding: 2px 14px 12px 42px;
    overflow-wrap: anywhere;
  }
  .cut {
    max-height: 15.5em;
    overflow: hidden;
    mask-image: linear-gradient(#000 calc(100% - 2.5em), transparent);
  }
  .more {
    margin-top: 6px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--accent-text);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  @media (max-width: 640px) {
    .body:not([hidden]) {
      padding-left: 14px;
    }
  }
</style>
