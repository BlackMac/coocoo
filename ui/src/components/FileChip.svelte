<script lang="ts">
  import { files } from '../lib/attached';
  import { fileIcon } from '../lib/fileKind';
  import { Folder, X } from '../lib/icons';

  // A file (or a folder with `count` files) of a message. A long name is cut before its extension.
  let {
    name,
    size,
    count,
    title,
    disabled = false,
    onremove,
  }: { name: string; size: string; count?: number; title?: string; disabled?: boolean; onremove?: () => void } = $props();

  const Icon = $derived(count === undefined ? fileIcon(name) : Folder);
  const dot = $derived(count === undefined && name.length - name.lastIndexOf('.') <= 9 ? name.lastIndexOf('.') : -1);
</script>

<div class="file" title={title ?? name}>
  <span class="ic"><Icon size={13} /></span>
  <span class="name"><span class="ellipsis">{dot > 0 ? name.slice(0, dot) : name}</span>{#if dot > 0}<span>{name.slice(dot)}</span>{/if}</span>
  <span class="faint num">{count === undefined ? size : `${files(count)}, ${size}`}</span>
  {#if onremove}<button type="button" aria-label="Remove {name}" title="Remove" {disabled} onclick={onremove}><X size={12} /></button>{/if}
</div>

<style>
  .file {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    max-width: min(280px, 100%);
    height: 30px;
    padding: 0 8px 0 3px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg-2);
    font-size: var(--fs-xs);
    white-space: nowrap;
  }
  .file:has(button) {
    padding-right: 4px;
  }
  .name {
    display: flex;
    min-width: 0;
  }
  .num {
    flex: none;
  }
  .ic {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    flex: none;
    border-radius: 3px;
    background: var(--bg-3);
    color: var(--text-3);
  }
  button {
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    flex: none;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  button:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
</style>
