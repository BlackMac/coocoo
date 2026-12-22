<script lang="ts">
  import type { ToolWait, WaitTarget } from '../lib/protocol';
  import { seconds } from '../lib/clock.svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ago, clock } from '../lib/format';
  import { href } from '../lib/router.svelte';
  import { agentState, STATE_LABEL } from '../lib/status';
  import { onlyServices, targetLabel } from '../lib/wait';

  // Below a running wait: each thing it waits for with how long that runs already and its last
  // sign of life, and the agent's own reason. A single target is named in the row above.
  let { wait, host, reason }: { wait: ToolWait; host: string | undefined; reason?: string } = $props();

  const targets = $derived(wait.targets ?? []);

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

{#if targets.length || reason}
  <div class="targets">
    {#each targets as t (`${t.kind}:${t.host ?? ''}:${t.id}`)}
      {@const f = facts(t)}
      {#if targets.length > 1 || f.length}
        <div class="t">
          {#if targets.length > 1}<span class="label ellipsis" class:mono={t.kind === 'command'} title={t.command ?? t.label}>{targetLabel(t, (x) => fleet.awaited(host, x))}</span>{/if}
          <span class="facts num">
            {f.join(' · ')}{#if t.kind === 'agent' && fleet.awaited(host, t)}{f.length ? ' · ' : ''}<a href={href({ name: 'agent', host: t.host ?? host ?? '', id: t.id })}>open</a>{/if}
          </span>
        </div>
      {/if}
    {/each}
    {#if onlyServices(wait)}<div class="warn">Services normally run until someone stops them, so this wait may never end by itself. Stop the agent's turn if nothing else is due.</div>{/if}
    {#if reason}<div class="reason">Reason given: {reason}</div>{/if}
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
  .facts,
  .reason {
    overflow-wrap: anywhere;
  }
</style>
