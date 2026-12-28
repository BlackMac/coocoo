<script lang="ts">
  import { foreignImages } from '../lib/foreignImages';
  import { renderMarkdown } from '../lib/markdown';
  import { ago } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import type { Card } from '../lib/protocol';
  import { NotebookPen } from '../lib/icons';
  import Pictures from '../components/Pictures.svelte';
  import { loadCardFile } from '../lib/files.svelte';

  // A card's refinement: the agent's Markdown plan and its mocks (images, HTML).
  // `clamp`: show the text cut to a few lines with "Show all" (cards on the board are narrow).
  let { host, projectId, card, clamp = false }: { host: string; projectId: string; card: Card; clamp?: boolean } = $props();
  let expanded = $state(false);
  let mdEl = $state<HTMLDivElement>();
  let overflows = $state(false);
  $effect(() => {
    void html;
    if (mdEl) overflows = mdEl.scrollHeight > mdEl.clientHeight + 1;
  });

  const r = $derived(card.refinement!);
  const html = $derived(renderMarkdown(r.text, `refinement:${card.id}:${r.at}`));
  const pictures = $derived((r.attachments ?? []).map((a) => ({ key: loadCardFile(host, projectId, card.id, 'attachment', a, r.at), name: a.name, html: a.mime === 'text/html' })));
</script>

<div class="refinement">
  <div class="rhead">
    <NotebookPen size={12} /><strong>Refinement</strong>
    <span class="faint ellipsis">{r.agentTitle ? `by ${r.agentTitle} · ` : ''}{ago(r.at, now.value)} ago</span>
  </div>
  <div class="md" class:clamped={clamp && !expanded} class:fade={clamp && !expanded && overflows} bind:this={mdEl} use:foreignImages={{ html, of: `${card.id}:${r.at}` }}>{@html html}</div>
  {#if clamp && (overflows || expanded)}
    <button class="more" onclick={() => (expanded = !expanded)}>{expanded ? 'Show less' : 'Show all'}</button>
  {/if}
  <Pictures {pictures} />
</div>

<style>
  .refinement {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: var(--r-lg);
    background: var(--bg-1);
  }
  .rhead {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    font-size: var(--fs-sm);
  }
  .rhead :global(svg) {
    flex: none;
    color: var(--accent);
  }
  .rhead .faint {
    font-size: var(--fs-xs);
  }
  .md {
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  .md.clamped {
    max-height: 180px;
    overflow: hidden;
  }
  .md.fade {
    mask-image: linear-gradient(to bottom, #000 70%, transparent);
  }
  .more {
    align-self: flex-start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .more:hover {
    text-decoration: underline;
  }
</style>
