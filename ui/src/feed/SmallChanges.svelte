<script lang="ts">
  import type { Snippet } from 'svelte';
  import { now } from '../lib/clock.svelte';
  import type { FeedEntry, Project } from '../lib/protocol';
  import { byDay, dayName } from '../lib/days';
  import ProjectMark from './ProjectMark.svelte';

  // Fixes and polish: one line each.
  let {
    entries,
    projectOf,
    nameOf,
    isNew,
    button,
    comments,
  }: {
    entries: FeedEntry[];
    projectOf: (e: FeedEntry) => Project | undefined;
    nameOf: (e: FeedEntry) => string;
    isNew: (e: FeedEntry) => boolean;
    /** At the end of a line. */
    button: Snippet<[FeedEntry]>;
    /** Below it. */
    comments: Snippet<[FeedEntry]>;
  } = $props();
</script>

{#each byDay(entries) as { day, entries: list } (day)}
  <h3>{dayName(day, now.value)}</h3>
  <ul>
    {#each list as e (e.id)}
      <li id="post-{e.id}">
        <span class="icon" title={nameOf(e)}><ProjectMark project={projectOf(e)} size={16} /></span>
        <span class="what" class:back={e.takenBackAt}>
          <span class="sr">{nameOf(e)}: </span>{#if e.url}<a href={e.url} target="_blank" rel="noopener noreferrer">{e.title}</a>{:else}{e.title}{/if}
        </span>
        {#if e.takenBackAt}<span class="faint">taken back</span>{:else if isNew(e)}<span class="dot" title="New"></span>{/if}
        {@render button(e)}
        {@render comments(e)}
      </li>
    {/each}
  </ul>
{:else}
  <p class="faint">No small changes in this time.</p>
{/each}

<style>
  h3 {
    margin: 12px 0 2px;
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  h3:first-child {
    margin-top: 0;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: 9px;
    padding: 7px 0;
    scroll-margin-top: 12px;
    line-height: 1.4;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .icon {
    display: flex;
    flex: none;
    height: 18px;
    align-items: center;
  }
  .what {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .back {
    color: var(--text-3);
    text-decoration: line-through;
  }
  a:hover {
    text-decoration: underline;
  }
  .dot {
    flex: none;
    width: 7px;
    height: 7px;
    margin-top: 6px;
    border-radius: 50%;
    background: var(--accent);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  p {
    margin: 0;
  }
</style>
