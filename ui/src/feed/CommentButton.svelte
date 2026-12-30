<script lang="ts">
  import type { FeedEntry } from '../lib/protocol';
  import { MessageSquareText } from '../lib/icons';
  import { readDraft } from './feed';

  // Opens what was said about an entry. `line`: beside a small change, so without words.
  let { entry, open, news, line, onclick }: { entry: FeedEntry; open: boolean; news: Set<string>; line?: boolean; onclick: () => void } = $props();

  const count = $derived(entry.comments?.length ?? 0);
  const label = $derived(count ? `${count} comment${count === 1 ? '' : 's'}` : 'Comment');
  const isNew = $derived(!!entry.comments?.some((c) => c.replies?.some((r) => news.has(r.id))));
  /** Read again when it closes: nothing else changes it. */
  const draft = $derived(!open && !!readDraft(entry.id));
  const extra = $derived(isNew ? 'New reply' : draft ? 'Draft' : '');
</script>

<button class="btn ghost" class:line type="button" aria-expanded={open} aria-label={line ? [`${label}: ${entry.title}`, extra].filter(Boolean).join(', ') : undefined} title={line ? label : undefined} {onclick}>
  <MessageSquareText size={14} />
  {#if !line}{label}{:else if count}<span class="num">{count}</span>{/if}
  {#if isNew}<span class="new">{line ? 'New' : extra}</span>{:else if draft}<span class="faint">{line ? '' : '· '}{extra}</span>{/if}
</button>

<style>
  .btn {
    align-self: flex-start;
    margin: 0 0 -6px -10px;
    font-size: var(--fs-sm);
    font-weight: 400;
  }
  .line {
    flex: none;
    height: 24px;
    margin: -3px -6px -3px 0;
    padding: 0 6px;
    color: var(--text-3);
  }
  .new {
    padding: 0 7px;
    border-radius: 99px;
    background: var(--accent);
    color: var(--accent-fg);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  @media (max-width: 640px) {
    .btn {
      height: 40px;
      margin-bottom: -10px;
    }
    .line {
      height: 40px;
      min-width: 40px;
      margin: -11px -10px -11px 0;
    }
  }
</style>
