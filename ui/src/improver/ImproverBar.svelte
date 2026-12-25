<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { bytes, cost, dateTime } from '../lib/format';
  import type { ImproverCost, ImproverCosts } from '../lib/protocol';

  // A few numbers over the feed, more of them unfolded. Unknown is `?`, never 0; `≥`: a host is
  // missing. Adding up the costs takes a while, which nothing waits for.
  let { host }: { host: string } = $props();

  const EVERY = 60_000;
  const SOON = 3_000;

  let costs = $state<ImproverCosts>();
  let failed = $state(false);

  $effect(() => fleet.watchStats());

  $effect(() => {
    if (fleet.conn !== 'open') return;
    const h = host;
    let timer: ReturnType<typeof setTimeout>;
    let over = false;
    const ask = async () => {
      clearTimeout(timer);
      if (document.visibilityState === 'visible') {
        try {
          const c = await fleet.improverCosts(h);
          if (over) return;
          [costs, failed] = [c, false];
        } catch {
          if (over) return;
          failed = true;
        }
      }
      timer = setTimeout(ask, costs?.refreshing && !failed ? SOON : EVERY);
    };
    void ask();
    document.addEventListener('visibilitychange', ask);
    return () => {
      over = true;
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', ask);
    };
  });

  const offline = $derived(fleet.hostList.filter((h) => !h.online));
  const agents = $derived(Object.values(fleet.agents).filter((a) => fleet.host(a.hostId)?.online));
  const working = $derived(agents.filter((a) => a.status === 'running' || a.status === 'starting').length);
  const waiting = $derived(agents.filter((a) => a.status === 'waiting').length);
  const memory = $derived(
    fleet.hostList.map((h) => {
      const s = h.online ? fleet.stats[h.id] : undefined;
      return { host: h, stats: s, share: s?.memTotal ? s.memUsed / s.memTotal : undefined };
    }),
  );
  /** The fullest host is the one to know about. */
  const fullest = $derived(memory.filter((m) => m.share !== undefined).sort((a, b) => b.share! - a.share!)[0]);

  const pending = $derived(!failed && (!costs || costs.refreshing));
  const least = (missing: boolean, text: string) => (missing ? `≥ ${text}` : text);
  const partial = $derived(!!costs?.missing?.length);
  const money = (v: number | undefined) => (v === undefined ? (pending ? '…' : '?') : least(partial, cost(v)));
  const sum = (c: ImproverCost) => c.own + c.agents;
  const count = (n: number) => `${n} agent${n === 1 ? '' : 's'}`;
  const known = $derived(costs?.at !== undefined);
</script>

{#snippet cell(value: string, label: string)}
  <span class="cell"><b>{value}</b><small>{label}</small></span>
{/snippet}

<details class="bar">
  <summary aria-label="Costs, agents and memory: show details">
    {@render cell(money(costs?.today), 'today')}
    {@render cell(money(costs?.all30), '30 days')}
    {@render cell(least(offline.length > 0, String(working)), waiting ? `at work, ${waiting} waiting` : 'at work')}
    {@render cell(fullest ? least(memory.some((m) => m.share === undefined), `${Math.round(fullest.share! * 100)} %`) : '?', fullest && memory.length > 1 ? `memory, ${fullest.host.name}` : 'memory')}
  </summary>
  <dl>
    <dt>All agents, today and 30 days</dt>
    <dd>{money(costs?.today)} · {money(costs?.all30)}</dd>
    <dt>The Improver, 30 days</dt>
    <dd>
      {#if known && costs}
        {least(partial, cost(costs.days30.own))} itself{costs.days30.agentCount ? `, ${least(partial, cost(costs.days30.agents))} by ${count(costs.days30.agentCount)} it started` : ''}
      {:else}{pending ? '…' : '?'}{/if}
    </dd>
    <dt>For its orders, 30 days</dt>
    <dd>
      {#if known && costs}
        {sum(costs.orders) ? 'about ' : ''}{least(partial, cost(sum(costs.orders)))}
        <span class="hint">
          Estimate: all that the coordinators{costs.orders.agentCount ? ` and ${count(costs.orders.agentCount)} they started then` : ''} used from getting an order to reporting back, so other work
          they did meanwhile is in it.
        </span>
      {:else}{pending ? '…' : '?'}{/if}
    </dd>
    <dt>Agents</dt>
    <dd>{least(offline.length > 0, String(working))} at work, {waiting} waiting for you{offline.length ? `. Not reachable: ${offline.map((h) => h.name).join(', ')}` : ''}</dd>
    {#each memory as m (m.host.id)}
      <dt>Memory of {m.host.name}</dt>
      <dd>{m.stats && m.share !== undefined ? `${bytes(m.stats.memUsed)} of ${bytes(m.stats.memTotal)} used` : `? ${m.host.online ? '' : '(offline)'}`}</dd>
    {/each}
  </dl>
  <p class="hint">
    Costs are what the tokens would cost at API prices, a subscription is billed differently.
    {#if known && costs?.at}Added up {dateTime(costs.at)}{costs.refreshing ? ', being renewed' : ''}.{:else if failed}They could not be read.{:else}Being added up, which can take a minute.{/if}
    {#if partial}≥ means at least that much. Missing: {costs?.missing?.join('; ')}.{/if}
  </p>
</details>

<style>
  .bar {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
  }
  summary {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
    padding: 10px 14px;
    list-style: none;
    cursor: pointer;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  .cell {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .cell b {
    font-size: var(--fs-lg);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .cell small {
    color: var(--text-2);
    font-size: var(--fs-xs);
    overflow-wrap: anywhere;
  }
  dl {
    display: grid;
    grid-template-columns: minmax(130px, auto) 1fr;
    gap: 6px 14px;
    margin: 0;
    padding: 10px 14px 0;
    border-top: 1px solid var(--border);
    font-size: var(--fs-sm);
  }
  dt {
    color: var(--text-2);
  }
  dd {
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
  }
  dd .hint {
    display: block;
  }
  p {
    margin: 0;
    padding: 10px 14px 12px;
  }
  @media (max-width: 640px) {
    summary {
      gap: 6px;
      padding: 10px 12px;
    }
    dl {
      grid-template-columns: 1fr;
      gap: 0;
    }
    dd {
      margin-bottom: 8px;
    }
  }
</style>
