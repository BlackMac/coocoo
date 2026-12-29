<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Upload } from '../lib/icons';

  // Lies over a place (positioned) while files are held over it.
  let { children }: { children: Snippet } = $props();
</script>

<div class="drophint" role="status"><span><Upload size={18} />{@render children()}</span></div>

<style>
  .drophint {
    position: absolute;
    inset: 6px;
    z-index: 5;
    display: grid;
    place-items: center;
    border: 2px dashed var(--accent);
    border-radius: 10px;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    pointer-events: none;
  }
  span {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 90%;
    padding: 8px 14px;
    border-radius: 99px;
    background: var(--bg-1);
    box-shadow: var(--shadow-pop);
    color: var(--accent-text);
    font-weight: 500;
  }
</style>
