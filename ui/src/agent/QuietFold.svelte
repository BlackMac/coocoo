<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { TimelineItem } from '../lib/protocol';
  import { firstLine, span } from '../lib/quiet';
  import { ChevronRight, Users } from '../lib/icons';

  // Reports of agents that need nothing from the user, as one line (lib/quiet.ts). What is in it stays
  // in the page: the browser's search finds it and opens it.
  let {
    reports,
    since,
    last,
    open,
    ontoggle,
    children,
  }: { reports: number; since: number; last: TimelineItem; open: boolean; ontoggle: (open: boolean) => void; children: Snippet } = $props();

  const id = $props.id();
  const line = $derived(firstLine(last.text ?? ''));
</script>

<div class="fold" class:open>
  <button class="head" aria-expanded={open} aria-controls={id} onclick={() => ontoggle(!open)}>
    <Users size={16} />
    <span class="what">
      <span>{reports === 1 ? '1 report from an agent' : `${reports} reports from agents`}, nothing for you</span>
      <span class="state">{span(since, last.ts)}{#if line && !open}{' · '}Last: {line}{/if}</span>
    </span>
    <span class="chevron"><ChevronRight size={16} /></span>
  </button>
  <div class="body" {id} hidden={open ? undefined : 'until-found'} onbeforematch={() => ontoggle(true)}>{@render children()}</div>
</div>

<style>
  .fold {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
  }
  .open {
    background: transparent;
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
    cursor: pointer;
  }
  .head:hover {
    background: var(--bg-hover);
  }
  .head > :global(svg),
  .chevron {
    flex: none;
    color: var(--text-3);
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
  .state {
    overflow: hidden;
    color: var(--text-2);
    font-size: var(--fs-sm);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .body:not([hidden]) {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 6px 14px 14px;
  }
  .body > :global(*) {
    content-visibility: auto;
    contain-intrinsic-size: auto 60px;
  }
  @media (max-width: 640px) {
    .body:not([hidden]) {
      padding: 4px 8px 10px;
    }
  }
</style>
