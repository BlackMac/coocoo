<script lang="ts" module>
  import type { FeedRule } from '../lib/protocol';

  export const THERE: Record<FeedRule, string> = { merged: 'Merged', released: 'Released', live: 'Live', done: 'Finished' };
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import { again, feedImage, files, small, want, whenNear } from '../lib/files.svelte';
  import type { FeedEntry, FeedImage, Project } from '../lib/protocol';
  import Dialog from '../components/Dialog.svelte';
  import PostFrame from '../components/PostFrame.svelte';
  import { ChevronDown } from '../lib/icons';
  import ProjectMark from './ProjectMark.svelte';

  // One finished thing. Its texts are an agent's: shown as text only. Its pictures come from the
  // host that keeps the post, never from another address.
  // `onmove`: asks which project it is about; without it the host cannot move it.
  let { post, project, name, isNew, onmove, comments }: { post: FeedEntry; project: Project | undefined; name: string; isNew?: boolean; onmove?: () => void; comments?: Snippet } = $props();

  const time = $derived(new Date(post.at).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }));
  const there = $derived([THERE[post.by], post.ref].filter(Boolean).join(post.by === 'released' ? ' in ' : ' · '));
  let large = $state<FeedImage>();
  const full = $derived(large && feedImage(post.hostId, post.id, large));
  // As in the list until the whole picture is there.
  const fitting = (image: FeedImage) => small(feedImage(post.hostId, post.id, image), 960);
  $effect(() => full && want(full, true));
</script>

<PostFrame id={post.id} title={post.title} text={post.text}>
  {#snippet meta()}
  <header>
    <ProjectMark {project} size={32} />
    <div class="who">
      {#if onmove}
        <button class="whose" type="button" aria-label="{name}: move to another project" title="Move to another project" onclick={onmove}><b>{name}</b><ChevronDown size={13} /></button>
      {:else}<b>{name}</b>{/if}
      <span class="meta">
        <time datetime={new Date(post.at).toISOString()}>{time}</time>
        · {#if post.url}<a href={post.url} target="_blank" rel="noopener noreferrer">{there}</a>{:else}{there}{/if}
      </span>
    </div>
    {#if post.takenBackAt}<span class="back">Taken back</span>{:else if isNew}<span class="new">New</span>{/if}
  </header>
  {/snippet}
  {#if post.table}
    <div class="table">
      <table>
        <thead><tr>{#each post.table.head as cell}<th>{cell}</th>{/each}</tr></thead>
        <tbody>
          {#each post.table.rows as row}
            <tr>{#each row as cell, i}{#if i}<td>{cell}</td>{:else}<th scope="row">{cell}</th>{/if}{/each}</tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
  {#if post.images?.length}
    <div class="pictures" class:several={post.images.length > 1} class:odd={post.images.length === 3}>
      {#each post.images as image (image.name)}
        {@const source = fitting(image)}
        {@const src = files[source.key]}
        <button
          type="button"
          class:tall={image.height > image.width}
          class:failed={src === ''}
          style:--ratio="{image.width} / {image.height}"
          disabled={src === undefined}
          aria-label="{src === '' ? 'Load again' : 'Enlarge'}: {image.alt}"
          onclick={() => (src ? (large = image) : again(source))}
          {@attach whenNear(source)}
        >
          {#if src}<img {src} alt={image.alt} />{:else if src === ''}<span class="faint">{image.alt}<br />Not loaded. Tap to try again.</span>{:else}<span class="spinner"></span>{/if}
        </button>
      {/each}
    </div>
  {/if}
  {@render comments?.()}
</PostFrame>

{#if large && full}
  <Dialog title={large.alt} fill onclose={() => (large = undefined)}>
    {#snippet actions()}{#if !files[full.key]}<span class="spinner" title="Loading the whole picture"></span>{/if}{/snippet}
    <img class="large" src={files[full.key] || files[fitting(large).key]} width={large.width} height={large.height} alt={large.alt} />
  </Dialog>
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .who {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    line-height: 1.35;
  }
  .whose {
    position: relative;
    display: flex;
    align-items: center;
    align-self: flex-start;
    gap: 3px;
    max-width: 100%;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    line-height: inherit;
    text-align: left;
    cursor: pointer;
  }
  .whose b {
    min-width: 0;
  }
  .whose > :global(svg) {
    flex: none;
    color: var(--text-3);
  }
  /* A finger finds it, the project's mark before it included. */
  .whose::after {
    position: absolute;
    inset: -12px -14px -2px -46px;
    content: '';
  }
  .whose:hover b {
    text-decoration: underline;
  }
  .meta {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .meta a:hover {
    text-decoration: underline;
  }
  .new,
  .back {
    padding: 0 7px;
    border-radius: 99px;
    background: var(--accent);
    color: var(--accent-fg);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  .back {
    background: var(--amber-soft);
    color: var(--text);
  }
  .table {
    overflow-x: auto;
    border: 1px solid var(--border);
    border-radius: var(--r);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    overflow-wrap: normal;
  }
  th,
  td {
    padding: 7px 10px;
    text-align: left;
    vertical-align: top;
  }
  thead th {
    background: var(--bg-2);
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 500;
  }
  tbody tr {
    border-top: 1px solid var(--border);
  }
  tbody th {
    color: var(--text-2);
    font-weight: 400;
  }
  .pictures {
    display: grid;
    gap: 4px;
    border-radius: var(--r);
    overflow: hidden;
  }
  .several {
    grid-template-columns: 1fr 1fr;
  }
  /* Beside each other all have one shape. */
  .several button {
    aspect-ratio: 16 / 10;
  }
  .odd button:first-child {
    grid-column: 1 / 3;
  }
  .pictures button {
    display: grid;
    aspect-ratio: var(--ratio);
    width: 100%;
    max-height: 420px;
    padding: 0;
    border: 0;
    place-items: center;
    overflow: hidden;
    background: var(--bg-3);
    cursor: zoom-in;
  }
  .pictures button:disabled {
    cursor: default;
  }
  .pictures .failed {
    padding: 12px;
    cursor: pointer;
  }
  .pictures img {
    width: 100%;
    height: 100%;
    min-height: 0;
    object-fit: cover;
  }
  .pictures .tall img {
    object-fit: contain;
  }
  .large {
    display: block;
    max-width: 100%;
    max-height: 100%;
    margin: auto;
    object-fit: contain;
  }
  @media (max-width: 640px) {
    /* Two would be too small beside each other. */
    .several:not(.odd) {
      grid-template-columns: 1fr;
    }
  }
</style>
