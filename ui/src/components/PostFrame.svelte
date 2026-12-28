<script lang="ts">
  import type { Snippet } from 'svelte';

  // The frame of a post, in the Feed and in the Improver's. Title and text are an agent's: text only.
  let {
    id,
    title,
    text,
    meta,
    lead,
    children,
  }: {
    id: string;
    title: string;
    text?: string;
    /** Above the title: whose it is, and since when. */
    meta: Snippet;
    /** Between title and text. */
    lead?: Snippet;
    children?: Snippet;
  } = $props();
</script>

<article id="post-{id}">
  {@render meta()}
  <h3 tabindex="-1">{title}</h3>
  {@render lead?.()}
  {#if text}<p>{text}</p>{/if}
  {@render children?.()}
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
  }
  h3 {
    margin: 0;
    font-size: 17px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.01em;
    text-wrap: balance;
  }
  h3:focus {
    outline: none;
  }
  p {
    margin: 0;
    font-size: 14px;
    line-height: 1.5;
    white-space: pre-line;
  }
</style>
