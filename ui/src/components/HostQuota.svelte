<script lang="ts">
  import { untrack } from 'svelte';
  import { now } from '../lib/clock.svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ago } from '../lib/format';
  import type { QuotaUsage, UsageCapacity } from '../lib/protocol';
  import { limitEnd } from '../lib/status';

  // How the subscriptions of the providers in use on a host stand: used share and end per window.
  let { host }: { host: string } = $props();

  /** Slower than quota moves in a glance; limits announce themselves. */
  const EVERY = 300_000;

  $effect(() => {
    const id = host;
    const load = () => untrack(() => document.visibilityState === 'visible' && fleet.loadQuota(id));
    load();
    const timer = setInterval(load, EVERY);
    document.addEventListener('visibilitychange', load);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', load);
    };
  });

  const used = (w: UsageCapacity) => (w.accounts ? w.used / w.accounts : 0);
  const pct = (w: UsageCapacity) => `${Math.round(used(w) * 100)}%`;
  const level = (w: UsageCapacity) => (used(w) >= 1 ? 'hot' : used(w) >= 0.9 ? 'warm' : '');
  const end = (w: UsageCapacity) => (w.resetsAt && w.resetsAt > now.value ? limitEnd(w.resetsAt, now.value) : undefined);
  const name = (w: UsageCapacity) => (w.name ? `${w.name} ${w.window}` : w.window);
  const title = (q: QuotaUsage, w: UsageCapacity) =>
    [`${q.provider}, ${name(w)} window: ${pct(w)} used`, w.accounts > 1 ? `of ${w.accounts} accounts together` : '', end(w) ? `${w.accounts > 1 ? 'the first ends' : 'ends'} ${end(w)}` : '', `as of ${ago(q.fetchedAt, now.value)}`].filter(Boolean).join(', ');
</script>

{#if fleet.quota[host]?.length}
  <div class="quota">
    {#each fleet.quota[host] as q (q.provider)}
      <div class="p">
        <span class="provider ellipsis">{q.provider}</span>
        <span class="ws num">
          {#each q.windows as w (name(w))}
            <span class="w" title={title(q, w)}>
              <span class="faint">{name(w)}</span>
              <b class={level(w)}>{pct(w)}</b>
              {#if end(w)}<span class="faint">until {end(w)}</span>{/if}
            </span>
          {/each}
        </span>
        {#if q.held && q.held.until > now.value}
          <span class="held">{q.held.reserve ? 'Automatic starts wait' : 'Paused'} until {limitEnd(q.held.until, now.value)}</span>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .quota {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 9px;
    border-top: 1px solid var(--border);
    font-size: var(--fs-xs);
  }
  .p {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px 12px;
    min-width: 0;
  }
  .provider {
    min-width: 0;
    max-width: 100%;
    color: var(--text-2);
    font-weight: 500;
  }
  .ws {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 12px;
  }
  .w {
    white-space: nowrap;
  }
  b {
    color: var(--text-2);
    font-weight: 500;
  }
  b.warm {
    color: var(--amber);
  }
  b.hot {
    color: var(--red);
  }
  .held {
    flex-basis: 100%;
    color: var(--blue);
  }
</style>
