<script lang="ts">
  import type { ToolWait, WaitTarget } from '../lib/protocol';
  import { seconds } from '../lib/clock.svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ago, clock } from '../lib/format';
  import { href } from '../lib/router.svelte';
  import { agentState, STATE_LABEL } from '../lib/status';
  import { onlyServices, targetLabel } from '../lib/wait';

  // Below a running wait: each thing it waits for with how long that runs already and its last
  // sign of life. Without a reason a single target is named in the row above.
  let { wait, host }: { wait: ToolWait; host: string | undefined } = $props();

  const targets = $derived(wait.targets ?? []);
  const named = $derived(!!wait.reason || targets.length > 1);

  /** Names alone do not say what they are. */
  const KIND: Partial<Record<WaitTarget['kind'], string>> = { agent: 'agent ', subagent: 'subagent ', reply: 'reply from ' };

  function facts(t: WaitTarget): string[] {
    const out: string[] = [];
    const agent = t.kind === 'agent' ? fleet.awaited(host, t) : undefined;
    if (agent) {
      const state = agentState(agent);
      out.push(state === 'needs' ? 'it needs you' : STATE_LABEL[state].toLowerCase());
      if (agent.todos?.current) out.push(agent.todos.current);
    }
    if (t.kind === 'service') out.push('service');
    if (t.startedAt) out.push(`running for ${clock(seconds.value - t.startedAt)}`);
    if (t.activity) out.push(t.activity);
    if (t.lastOutputAt) {
      const what = t.kind === 'subagent' ? 'last sign of life' : 'last output';
      const when = ago(t.lastOutputAt, seconds.value);
      out.push(when === 'now' ? `${what} just now` : `${what} ${when} ago`);
    }
    return out;
  }
</script>

{#if targets.length}
  <div class="targets">
    {#each targets as t (`${t.kind}:${t.host ?? ''}:${t.id}`)}
      {@const f = facts(t)}
      {#if named || f.length}
        <div class="t">
          {#if named}<span class="label ellipsis" class:mono={t.kind === 'command' && !t.title} title={t.command ?? t.label}>{KIND[t.kind] ?? ''}{targetLabel(t, (x) => fleet.awaitedName(host, x))}</span>{/if}
          <span class="facts num">
            {f.join(' · ')}{#if t.kind === 'agent' && fleet.awaited(host, t)}{f.length ? ' · ' : ''}<a href={href({ name: 'agent', host: t.host ?? host ?? '', id: t.id })}>open</a>{/if}
          </span>
        </div>
      {/if}
    {/each}
    {#if onlyServices(wait)}<div class="warn">Services normally run until someone stops them, so this wait may never end by itself. Stop the agent's turn if nothing else is due.</div>{/if}
  </div>
{/if}

<style>
  .targets {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 0 10px 8px 31px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    line-height: 16px;
  }
  .t {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .label {
    color: var(--text-2);
  }
  .warn {
    color: var(--amber);
  }
  .facts {
    overflow-wrap: anywhere;
  }
</style>
