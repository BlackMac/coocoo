<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import type { FsEntry } from '../lib/protocol';
  import { ArrowUp, Folder, FolderGit2 } from '../lib/icons';

  // Picks a directory on `host`: a click selects one of the listed directories as `path`, a
  // double click opens it. Opens at `start`, or at the home directory without one or when `start`
  // is gone.
  let { host, path = $bindable(''), start }: { host: string; path?: string; start?: string } = $props();

  let dir = $state<{ path: string; parent?: string; entries: FsEntry[] } | null>(null);
  let listing = $state(false);

  export async function browse(p?: string) {
    if (!host) return;
    listing = true;
    try {
      const call = fleet.call('fs.list', p ? { path: p } : {}, host);
      dir = await (p && p === start && !dir ? call.catch(() => fleet.call('fs.list', {}, host)) : call);
      path = dir.path;
    } catch (err) {
      ui.error('Cannot list directory', err);
    } finally {
      listing = false;
    }
  }

  $effect(() => {
    if (host) untrack(() => void browse(start));
  });
</script>

<div class="browser">
  <div class="bar">
    <button type="button" class="btn ghost sm" disabled={!dir?.parent || listing} onclick={() => browse(dir?.parent)}><ArrowUp size={13} /> Up</button>
    <span class="cur mono ellipsis">{dir?.path ?? ''}</span>
    {#if listing}<span class="spinner"></span>{/if}
  </div>
  <div class="entries">
    {#each dir?.entries.filter((e) => e.isDir) ?? [] as e (e.path)}
      <button type="button" class="entry" class:git={e.isGit} ondblclick={() => browse(e.path)} onclick={() => (path = e.path)} class:sel={path === e.path}>
        {#if e.isGit}<FolderGit2 size={14} />{:else}<Folder size={14} />{/if}
        <span class="ellipsis">{e.name}</span>
        {#if e.isGit}<span class="chip">git</span>{/if}
      </button>
    {:else}
      <div class="none">{listing ? '' : 'No subdirectories'}</div>
    {/each}
  </div>
</div>

<style>
  .browser {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    overflow: hidden;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 34px;
    padding: 0 8px 0 4px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-2);
  }
  .cur {
    flex: 1;
    color: var(--text-2);
    font-size: 11.5px;
  }
  .entries {
    height: 220px;
    overflow-y: auto;
    padding: 4px;
  }
  .entry {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    text-align: left;
    cursor: pointer;
  }
  .entry:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .entry.sel {
    background: var(--accent-soft);
    color: var(--text);
  }
  .entry.git {
    color: var(--text);
  }
  .entry .chip {
    margin-left: auto;
    height: 16px;
  }
  .none {
    padding: 20px;
    text-align: center;
    color: var(--text-3);
  }
</style>
