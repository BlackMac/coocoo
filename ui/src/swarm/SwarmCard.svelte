<script lang="ts">
  // What is known about the selected node, with the way to its chat.
  import { now } from '../lib/clock.svelte';
  import { ago, dateTime } from '../lib/format';
  import { ArrowRight, X } from '../lib/icons';
  import { href } from '../lib/router.svelte';
  import type { AgentNode, Swarm } from './model';
  import { PERSON, talks } from './model';
  import { agentName, plural, stateName, turns } from './names';
  import RoleIcon from './RoleIcon.svelte';

  let { swarm, id, period, onselect }: { swarm: Swarm; id: string; period: string; onselect: (id: string | null) => void } = $props();

  const node = $derived(swarm.agents.find((a) => a.id === id));
  const host = $derived(swarm.hosts.find((h) => h.id === node?.host));
  const project = $derived(swarm.groups.find((g) => g.id === node?.parent));
  const partners = $derived(talks(swarm, id).slice(0, node ? 4 : 6));
  const origin = $derived(
    node && { user: 'You', agent: 'An agent', coordinator: 'Coocoo, as the coordinator', schedule: 'A schedule', api: 'A program, via the API', unknown: 'Unknown' }[node.role],
  );
</script>

{#snippet person(other: string, label?: string)}
  {@const found = swarm.agents.find((a) => a.id === other)}
  {#if other === PERSON}<button class="link" onclick={() => onselect(PERSON)}>You</button>
  {:else if found}<button class="link" onclick={() => onselect(other)}>{agentName(found, swarm)}</button>
  {:else}{label ?? `Agent ${other.slice(0, 6)}`} <span class="faint">(not in the picture)</span>{/if}
{/snippet}

{#snippet talk(n: AgentNode | undefined)}
  <dt>{n ? 'Messages with' : 'Most messages to'}</dt>
  <dd>
    {#each partners as p (p.id)}
      <div class="partner">
        <span class="who">{@render person(p.id)}</span>
        <span class="num faint">
          {#if !n}{p.sent.toLocaleString()}{:else}{p.sent.toLocaleString()} sent · {p.received.toLocaleString()} received{/if}
        </span>
      </div>
    {:else}Nobody {period}{/each}
  </dd>
{/snippet}

<section class="swcard" aria-label="Selected node" aria-live="polite">
  <button class="btn ghost icon close" aria-label="Close" title="Close (Esc)" onclick={() => onselect(null)}><X size={16} /></button>
  {#if node}
    <h2><RoleIcon role={node.role} size={13} /><span>{agentName(node, swarm)}</span></h2>
    <p class="state" data-state={node.state}>
      {stateName(node)} <span class="faint">· {turns(node)} {node.counted ? period : ''}</span>
    </p>
    <dl>
      <dt>Project</dt>
      <dd>{project?.label} <span class="faint">on {host?.label}</span></dd>
      <dt>Last activity</dt>
      <dd>
        {#if node.lastActivity}<span title={dateTime(node.lastActivity)}>{node.lastActivity > now.value - 5000 ? 'now' : `${ago(node.lastActivity, now.value)} ago`}</span>{:else}Unknown{/if}
      </dd>
      <dt>Started by</dt>
      <dd>{#if node.startedBy}{@render person(node.startedBy.id, node.startedBy.label)}{:else}{origin}{/if}</dd>
      {@render talk(node)}
      {#if node.api}
        <dt>Via the API</dt>
        <dd>{plural(node.api, 'message')} <span class="faint">not counted as yours</span></dd>
      {/if}
      {#if node.strangers}
        <dt>Unknown senders</dt>
        <dd>{plural(node.strangers, 'message')} <span class="faint">from agents that are not in the picture</span></dd>
      {/if}
    </dl>
    {#if node.label !== undefined && host?.status !== 'offline'}
      <a class="btn primary chat" href={href({ name: 'agent', host: node.host, id: node.id })}>Open chat <ArrowRight size={14} /></a>
    {/if}
  {:else}
    <h2><span>You</span></h2>
    <p class="state">{plural(swarm.person.weight, 'message')} <span class="faint">to agents {period}</span></p>
    <dl>
      {@render talk(undefined)}
      {#if swarm.person.api}
        <dt>Via the API</dt>
        <dd>{plural(swarm.person.api, 'message')} <span class="faint">from programs or your own apps, not counted as yours</span></dd>
      {/if}
    </dl>
  {/if}
</section>

<style>
  .swcard {
    padding: 12px 14px 14px;
    overflow-y: auto;
    overscroll-behavior: contain;
    background: var(--bg-1);
    box-shadow: var(--shadow-pop);
    user-select: text;
  }
  .close {
    float: right;
    margin: -4px -6px 0 8px;
  }
  h2 {
    display: flex;
    gap: 7px;
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: 600;
    line-height: 1.35;
    overflow-wrap: anywhere;
  }
  h2 :global(svg) {
    margin-top: 4px;
  }
  .state {
    margin: 2px 0 10px;
    color: var(--text-2);
  }
  .state[data-state='needs'] {
    color: var(--amber);
    font-weight: 600;
  }
  .state[data-state='error'] {
    color: var(--red);
  }
  .state .faint {
    font-weight: 400;
  }
  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: baseline;
    gap: 5px 12px;
    margin: 0;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .partner {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 0 10px;
  }
  .partner + .partner {
    margin-top: 3px;
  }
  .link {
    all: unset;
    color: var(--accent-text);
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
    border-radius: var(--r-sm);
  }
  .chat {
    margin-top: 12px;
  }
  @media (pointer: coarse) {
    .link {
      padding: 5px 0;
    }
    .chat {
      height: 38px;
      padding: 0 16px;
    }
    .close {
      width: 40px;
      height: 40px;
      margin: -8px -10px 0 4px;
    }
  }
</style>
