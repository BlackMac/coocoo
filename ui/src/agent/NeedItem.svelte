<script lang="ts">
  import NeedCard from '../components/NeedCard.svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { Inbox } from '../lib/icons';
  import { outcome } from '../lib/needs';
  import type { TimelineItem } from '../lib/protocol';

  // What a `coocoo_needs_you` call added to “Needs you”, in the chat: the same entry with the same
  // state, answered here or there.
  let { item, host }: { item: TimelineItem; host: string } = $props();

  const id = $derived(/^Added to the user's list as need (\w+)/.exec(item.tool?.output ?? '')?.[1]);
  const need = $derived(id ? fleet.needs[key(host, id)] : undefined);
  const live = $derived(need && !need.closed ? fleet.needsItems.find((i) => i.need?.id === id && i.host === host) : undefined);
  const title = $derived.by(() => {
    if (need) return need.title;
    try {
      return String(JSON.parse(item.tool?.args ?? '').title ?? '');
    } catch {
      return '';
    }
  });
  let open = $state(false);
</script>

{#if id && title}
  {#if open && live}
    <NeedCard item={live} />
  {:else}
    <div class="need" class:live={!!live}>
      <Inbox size={16} />
      <div class="what">
        <span>{title}</span>
        <span class="state">{need?.closed ? outcome(need) : live ? 'In Needs you' : 'Settled'}</span>
      </div>
      {#if live}<button class="btn" onclick={() => (open = true)}>{live.kind === 'decision' ? 'Answer' : 'Show'}</button>{/if}
    </div>
  {/if}
{/if}

<style>
  .need {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
    overflow-wrap: anywhere;
  }
  .live {
    border-color: color-mix(in srgb, var(--amber) 45%, var(--border));
    background: color-mix(in srgb, var(--amber) 6%, var(--bg-1));
  }
  .need > :global(svg) {
    flex: none;
    color: var(--text-3);
  }
  .live > :global(svg) {
    color: var(--amber);
  }
  .what {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .state {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  @media (max-width: 640px) {
    .btn {
      height: 44px;
      padding: 0 16px;
    }
  }
</style>
