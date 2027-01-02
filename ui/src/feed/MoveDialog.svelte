<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { Check } from '../lib/icons';
  import type { FeedEntry } from '../lib/protocol';
  import { ui } from '../lib/ui.svelte';
  import Dialog from '../components/Dialog.svelte';
  import ProjectMark from './ProjectMark.svelte';

  // Which project an entry is shown under: one tap on another moves it there. Only projects of the host
  // that keeps the entry.
  let { entry, onmoved, onclose }: { entry: FeedEntry; onmoved: (e: FeedEntry) => void; onclose: () => void } = $props();

  const projects = $derived(
    Object.values(fleet.projects)
      .filter((p) => p.hostId === entry.hostId && fleet.improvers[p.hostId]?.home?.projectId !== p.id)
      .sort((a, b) => a.name.localeCompare(b.name)),
  );
  /** Where it goes right now. */
  let busy = $state('');

  async function move(e: FeedEntry, projectId: string) {
    const moved = await fleet.call('feed.move', { id: e.id, projectId }, e.hostId);
    onmoved(moved);
    return moved;
  }

  async function choose(projectId: string) {
    if (projectId === entry.projectId) return onclose();
    const { projectId: from, title } = entry;
    busy = projectId;
    try {
      const moved = await move(entry, projectId);
      onclose();
      const back = fleet.project(moved.hostId, from) && { label: 'Undo', run: () => void move(moved, from).catch((err) => ui.error('Not moved back', err)) };
      ui.toast('success', `Moved to ${moved.projectName}`, title, back);
    } catch (err) {
      busy = '';
      ui.error('Not moved', err);
    }
  }
</script>

<Dialog title="Which project is this about?" width={420} {onclose}>
  <p>{entry.title}</p>
  <ul>
    {#each projects as p (p.id)}
      {@const here = p.id === entry.projectId}
      <li>
        <button type="button" aria-current={here || undefined} disabled={!!busy} onclick={() => choose(p.id)}>
          <ProjectMark project={p} size={22} /><span>{p.name}</span>
          {#if busy === p.id}<span class="spinner"></span>{:else if here}<Check size={16} />{/if}
        </button>
      </li>
    {/each}
  </ul>
</Dialog>

<style>
  p {
    margin: 0 0 8px;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  ul {
    margin: 0 -8px;
    padding: 0;
    list-style: none;
  }
  button {
    display: flex;
    align-items: center;
    gap: 11px;
    width: 100%;
    min-height: 36px;
    padding: 4px 8px;
    border: 0;
    border-radius: var(--r);
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  button > span:not(.spinner) {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  button:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  [aria-current] {
    font-weight: 600;
  }
  @media (max-width: 640px) {
    button {
      min-height: 46px;
    }
  }
</style>
