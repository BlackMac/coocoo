<script lang="ts">
  import { fleet, key } from '../lib/fleet.svelte';
  import { loadCardFile } from '../lib/files.svelte';
  import { foreignImages } from '../lib/foreignImages';
  import { renderMarkdown } from '../lib/markdown';
  import { href } from '../lib/router.svelte';
  import RefinementView from '../agent/RefinementView.svelte';
  import Dialog from './Dialog.svelte';
  import Pictures from './Pictures.svelte';

  // The board's card an entry of “Needs you” is about, to be read before answering: its text, plan
  // and pictures. It is changed on the board.
  let { host, projectId, cardId, onclose }: { host: string; projectId: string; cardId: string; onclose: () => void } = $props();

  let error = $state('');
  let loaded = $state(false);
  $effect(() => {
    fleet.loadBoard(host, projectId).then(
      () => (loaded = true),
      (err) => (error = err instanceof Error ? err.message : String(err)),
    );
  });
  const card = $derived(fleet.boards[key(host, projectId)]?.cards.find((c) => c.id === cardId));
  const html = $derived(card?.body ? renderMarkdown(card.body, `card:${card.id}:${card.updatedAt}`) : '');
  const pictures = $derived((card?.images ?? []).map((a) => ({ key: loadCardFile(host, projectId, cardId, 'image', a, a.size), name: a.name, html: false })));
</script>

<Dialog title={card?.title ?? 'Card'} width={760} {onclose}>
  <div class="view">
    {#if card}
      {#if card.refinement}<RefinementView {host} {projectId} {card} />{/if}
      {#if html}<div class="md" use:foreignImages={{ html, of: `${card.id}:${card.updatedAt}` }}>{@html html}</div>{/if}
      <Pictures {pictures} />
      {#if card.note}<p><span class="faint">Note:</span> {card.note}</p>{/if}
      {#if !card.refinement && !html && !pictures.length && !card.note}<p class="faint">This card has only its title.</p>{/if}
    {:else if error}
      <p>Could not load the card: {error}</p>
    {:else if loaded}
      <p>This card is no longer on the board.</p>
    {:else}
      <span class="spinner"></span>
    {/if}
  </div>
  {#snippet footer()}
    <a class="btn" href={href({ name: 'project', host, id: projectId })}>Go to the board</a>
    <button class="btn primary" onclick={onclose}>Back</button>
  {/snippet}
</Dialog>

<style>
  .view {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
</style>
