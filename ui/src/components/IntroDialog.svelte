<script lang="ts">
  import { tick, type Snippet } from 'svelte';
  import { ui } from '../lib/ui.svelte';
  import Dialog from './Dialog.svelte';

  // The frame of every introduction (`lib/intro.svelte.ts`): steps, and a way out in each of them.
  let {
    title,
    step,
    steps,
    children,
    next = 'Next',
    choice = false,
    busy = false,
    onnext,
  }: {
    title: string;
    /** From 0. */
    step: number;
    steps: number;
    children: Snippet;
    /** Label of the button that goes on. */
    next?: string;
    /** This step asks: “Not now” and `next` get the same weight. */
    choice?: boolean;
    busy?: boolean;
    onnext: () => void;
  } = $props();

  let content = $state<HTMLDivElement>();
  let shown = 0;
  const last = $derived(step === steps - 1);

  // The new step is read out, and starts at its top.
  $effect(() => {
    if (step === shown) return;
    shown = step;
    void tick().then(() => {
      content?.focus({ preventScroll: true });
      content?.parentElement?.scrollTo({ top: 0 });
    });
  });
</script>

<Dialog {title} width={560} onclose={() => !busy && (ui.dialog = null)}>
  <div class="content" tabindex="-1" role="group" aria-label="{title}, step {step + 1} of {steps}" bind:this={content}>
    {@render children()}
  </div>
  {#snippet footer()}
    {#if !choice}
      <span class="dots" aria-hidden="true">{#each { length: steps } as _, i (i)}<i class:on={i === step}></i>{/each}</span>
    {/if}
    {#if choice || !last}
      <button class="btn" class:even={choice} type="button" disabled={busy} onclick={() => (ui.dialog = null)}>Not now</button>
    {/if}
    <button class="btn" class:even={choice} class:primary={!choice} type="button" disabled={busy} onclick={onnext}>
      {#if busy}<span class="spinner"></span>{/if}
      {next}
    </button>
  {/snippet}
</Dialog>

<style>
  .content {
    display: flex;
    flex-direction: column;
    gap: 14px;
    outline: none;
  }
  .dots {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-right: auto;
  }
  i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--border-strong);
  }
  .on {
    background: var(--accent);
  }
  .even {
    flex: 1;
  }
  @media (max-width: 640px) {
    .btn {
      height: 44px;
      padding: 0 16px;
      font-size: 14px;
    }
  }
</style>
