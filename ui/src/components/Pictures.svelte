<script lang="ts" module>
  import type { Source } from '../lib/files.svelte';

  /** `name` is shown below it. */
  export interface Picture {
    source: Source;
    name: string;
  }
</script>

<script lang="ts">
  import { ChevronLeft, ChevronRight, Maximize, ZoomIn, ZoomOut } from '../lib/icons';
  import { again, files, small, want, whenNear } from '../lib/files.svelte';
  import Dialog from './Dialog.svelte';
  import DraftFrame from './DraftFrame.svelte';

  // Pictures and HTML drafts of agents as thumbnails, with a viewer over the whole window.
  let { pictures }: { pictures: Picture[] } = $props();

  // The picture open in the viewer, which takes the whole window. Images fit it, or show at their
  // own size (scrolling) after a click on them or Zoom; Full screen hands the picture the screen.
  let view = $state<number | null>(null);
  const shown = $derived(view === null ? undefined : pictures[view]);
  $effect(() => shown && want(shown.source, true));
  /** As in the thumbnail until the whole picture is there. */
  const src = $derived(shown && (files[shown.source.key] || files[small(shown.source).key]));
  let actual = $state(false);
  let stage = $state<HTMLDivElement>();
  const canFullscreen = typeof document !== 'undefined' && document.fullscreenEnabled;
  function open(i: number) {
    const source = small(pictures[i].source);
    if (files[source.key] === '') again(source);
    view = i;
    actual = false;
  }
  const step = (d: number) => view !== null && open((view + d + pictures.length) % pictures.length);
  /** Focus moves into the stage, so Escape still closes the viewer once full screen is left. */
  async function fullscreen() {
    await stage?.requestFullscreen();
    stage?.focus({ preventScroll: true });
  }
  function onkeydown(e: KeyboardEvent) {
    if (view === null || pictures.length < 2 || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return;
    e.preventDefault();
    step(e.key === 'ArrowLeft' ? -1 : 1);
  }
</script>

{#if pictures.length}
  <div class="atts">
    {#each pictures as p, i (p.source.key)}
      {@const source = small(p.source)}
      {@const thumb = files[source.key]}
      <button class="att" onclick={() => open(i)} title="Open {p.name}">
        <span class="thumb" {@attach whenNear(source)}>
          {#if thumb === undefined}
            <span class="spinner"></span>
          {:else if !thumb}
            <span class="faint">Not loaded. Tap to try again.</span>
          {:else if source.html}
            <DraftFrame html={thumb} title={p.name} scale={0.2} />
          {:else}
            <img src={thumb} alt={p.name} />
          {/if}
        </span>
        <span class="aname">{p.name}</span>
      </button>
    {/each}
  </div>
{/if}

<svelte:window {onkeydown} />

{#if shown}
  {@const p = shown}
  <Dialog title={pictures.length > 1 ? `${p.name} (${view! + 1} of ${pictures.length})` : p.name} fill onclose={() => (view = null)}>
    {#snippet actions()}
      {#if pictures.length > 1}
        <button class="btn ghost icon sm" onclick={() => step(-1)} aria-label="Previous picture" title="Previous (←)"><ChevronLeft size={15} /></button>
        <button class="btn ghost icon sm" onclick={() => step(1)} aria-label="Next picture" title="Next (→)"><ChevronRight size={15} /></button>
      {/if}
      {#if src && !files[p.source.key]}<span class="spinner" title="Loading the whole picture"></span>{/if}
      {#if !p.source.html && src}
        <button class="btn ghost icon sm" onclick={() => (actual = !actual)} aria-label={actual ? 'Fit to window' : 'Actual size'} title={actual ? 'Fit to window' : 'Actual size'}>
          {#if actual}<ZoomOut size={15} />{:else}<ZoomIn size={15} />{/if}
        </button>
      {/if}
      {#if canFullscreen && src}
        <button class="btn ghost icon sm" onclick={fullscreen} aria-label="Full screen" title="Full screen (Esc to leave)"><Maximize size={15} /></button>
      {/if}
    {/snippet}
    <div class="stage" class:actual tabindex="-1" bind:this={stage}>
      {#if !src && files[p.source.key] === ''}
        <button class="btn" onclick={() => again(p.source)}>Not loaded. Try again</button>
      {:else if !src}
        <span class="spinner"></span>
      {:else if p.source.html}
        <DraftFrame html={src} title={p.name} />
      {:else}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <img {src} alt={p.name} onclick={() => (actual = !actual)} />
      {/if}
    </div>
  </Dialog>
{/if}

<style>
  .atts {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
    gap: 8px;
  }
  .att {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    max-width: 168px;
    padding: 4px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text-2);
    font-size: var(--fs-xs);
    text-align: left;
    cursor: zoom-in;
  }
  .att:hover {
    border-color: var(--border-strong);
    color: var(--text);
  }
  .thumb {
    position: relative;
    display: grid;
    place-items: center;
    height: 100px;
    overflow: hidden;
    border-radius: var(--r-sm);
    background: var(--bg-2);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: top;
  }
  .aname {
    display: -webkit-box;
    overflow: hidden;
    padding: 0 2px;
    overflow-wrap: anywhere;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  /* Fills the viewer's body; also the element taken to full screen. */
  .stage {
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    border-radius: var(--r);
    background: var(--bg-2);
    outline: none;
  }
  .stage:fullscreen {
    border-radius: 0;
  }
  .stage img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    cursor: zoom-in;
  }
  /* Actual size: the image as large as it is, scrolling when it does not fit. */
  .stage.actual {
    display: block;
    overflow: auto;
  }
  .stage.actual img {
    display: block;
    max-width: none;
    max-height: none;
    margin: auto;
    cursor: zoom-out;
  }
</style>
