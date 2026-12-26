<script lang="ts">
  import { DRAFT_BLOCKED, draftDocument } from '../lib/drafts';
  import { fleet } from '../lib/fleet.svelte';

  // An HTML draft, filling its container. It runs without the app's origin, so its scripts cannot reach the
  // token, and loads nothing from elsewhere (lib/drafts.ts). `scale`: a still preview, the page laid out at
  // 800 px wide and shown that much smaller.
  let { html, title, scale }: { html: string; title: string; scale?: number } = $props();

  const doc = $derived(draftDocument(html));
  let frame = $state<HTMLIFrameElement>();
  let loads = $state(0);
  let blocked = $state(false);
  $effect(() => {
    void doc;
    blocked = false;
  });

  // From the daemon the draft gets a page around it (public/draft.html). The desktop app shows it directly;
  // there the app's own policy also blocks the draft's scripts.
  $effect(() => {
    if (loads && !fleet.native) frame?.contentWindow?.postMessage(doc, '*');
  });

  function onmessage(e: MessageEvent) {
    if (e.data === DRAFT_BLOCKED && frame && e.source === frame.contentWindow) blocked = true;
  }
</script>

<svelte:window {onmessage} />

{#snippet page(mini: boolean)}
  <iframe
    bind:this={frame}
    class:mini
    style:transform={mini ? `scale(${scale})` : undefined}
    src={fleet.native ? undefined : 'draft.html'}
    srcdoc={fleet.native ? doc : undefined}
    sandbox="allow-scripts"
    {title}
    inert={mini}
    onload={() => loads++}
  ></iframe>
{/snippet}

{#if scale}
  {@render page(true)}
{:else}
  <div class="draft">
    {@render page(false)}
    {#if blocked}<p role="status">Drafts load no content from the network. Something in this one was blocked.</p>{/if}
  </div>
{/if}

<style>
  .draft {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    min-height: 0;
  }
  iframe {
    flex: 1;
    width: 100%;
    min-height: 0;
    border: 0;
    background: #fff;
  }
  .mini {
    position: absolute;
    top: 0;
    left: 0;
    width: 800px;
    height: 500px;
    transform-origin: 0 0;
    pointer-events: none;
  }
  p {
    flex: none;
    margin: 0;
    padding: 6px 12px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
</style>
