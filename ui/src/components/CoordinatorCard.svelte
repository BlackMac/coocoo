<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { now } from '../lib/clock.svelte';
  import { href } from '../lib/router.svelte';
  import { agentState } from '../lib/status';
  import { ui } from '../lib/ui.svelte';
  import { Network, Settings } from '../lib/icons';
  import DelegationChip from './DelegationChip.svelte';
  import RoleChip from './RoleChip.svelte';

  // A project's coordinator: its state, the last and the next round, what the project's other
  // agents are doing, and a line to tell it something. Switched off, an offer to set it up.
  let { host, projectId }: { host: string; projectId: string } = $props();

  const c = $derived(fleet.coordinator(host, projectId));
  const on = $derived(!!c?.enabled);
  const agent = $derived(c ? fleet.agent(host, c.agentId) : undefined);
  const st = $derived(agent ? agentState(agent) : undefined);
  const delegated = $derived(agent ? fleet.delegation(agent) : undefined);
  const worktrees = $derived(fleet.project(host, projectId)?.git?.worktrees);

  const stats = $derived.by(() => {
    let working = 0;
    let idle = 0;
    let waiting = 0;
    for (const a of fleet.agentsOf(host, projectId)) {
      if (a.id === c?.agentId || a.status === 'stopped') continue;
      if (a.status === 'starting' || a.status === 'running') working++;
      else if (a.status === 'idle' || a.status === 'hibernated') idle++;
      if (a.status === 'waiting' || a.pendingRequests > 0) waiting++;
    }
    const removable = worktrees?.filter((w) => !w.isMain && w.changed === 0 && (w.baseAhead === 0 || w.changesInBase)).length ?? 0;
    return { working, idle, waiting, removable };
  });

  /** "today 07:30", "tomorrow 07:30", "12 Dec 07:30", in the browser's zone. */
  function when(ts: number, ref: number): string {
    const d = new Date(ts);
    const time = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', hour12: false });
    const day = (t: Date) => new Date(t.getFullYear(), t.getMonth(), t.getDate()).getTime();
    const days = Math.round((day(d) - day(new Date(ref))) / 86_400_000);
    const label = days === 0 ? 'today' : days === 1 ? 'tomorrow' : days === -1 ? 'yesterday' : d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
    return `${label} ${time}`;
  }

  const rounds = $derived.by(() => {
    if (!c) return '';
    const r = c.lastRound;
    if (!c.nextRoundAt && r?.outcome !== 'started') return 'first round after your first message';
    const last = !r
      ? 'no round yet'
      : r.outcome === 'started'
        ? `round ${when(r.at, now.value)}`
        : `round ${when(r.at, now.value)} ${r.outcome}${r.message ? `: ${r.message}` : ''}`;
    return c.nextRoundAt ? `${last} · next ${when(c.nextRoundAt, now.value)}` : last;
  });

  const settings = () => (ui.dialog = { kind: 'coordinator', hostId: host, projectId });

  let text = $state('');
  let sending = $state(false);

  async function send(e: SubmitEvent) {
    e.preventDefault();
    const message = text.trim();
    if (!message || sending || !c) return;
    sending = true;
    try {
      await fleet.call('agents.prompt', { id: c.agentId, message, mode: 'auto' }, host, 60_000);
      // Shown in its chat until omp's `user` item replaces it.
      fleet.noteSent(host, c.agentId, message);
      text = '';
    } catch (err) {
      ui.error('Could not reach the coordinator', err);
    } finally {
      sending = false;
    }
  }
</script>

{#if on && c}
  <div class="card coord">
    <div class="row">
      <div class="ico"><Network size={16} /></div>
      <div class="grow">
        <div class="row head">
          <span class="name ellipsis" title={agent && fleet.nameOf(agent)}>{agent ? fleet.nameOf(agent) : 'Coordinator'}</span>
          {#if agent}<RoleChip {agent} />{/if}
          {#if st}<span class="pill" data-state={st}>{agent ? fleet.stateLabel(agent) : ''}</span>{/if}
          {#if delegated}<DelegationChip d={delegated} />{/if}
          <span class="faint ellipsis" class:bad={c.lastRound?.outcome === 'failed'} title={rounds}>{rounds}</span>
        </div>
        <div class="preview ellipsis">{agent?.preview || ' '}</div>
      </div>
      <a class="btn" href={href({ name: 'agent', host, id: c.agentId })}>Open chat</a>
      <button class="btn ghost icon" title="Coordinator settings" aria-label="Coordinator settings" onclick={settings}><Settings size={14} /></button>
    </div>
    <div class="stats num">
      <span><b>{stats.working}</b> {stats.working === 1 ? 'agent' : 'agents'} working</span>
      <span><b>{stats.idle}</b> idle</span>
      {#if worktrees}
        <span><b>{worktrees.length}</b> {worktrees.length === 1 ? 'worktree' : 'worktrees'}, <b>{stats.removable}</b> safe to remove</span>
      {/if}
      <span class:needs={stats.waiting > 0}><b>{stats.waiting}</b> waiting for you</span>
    </div>
    <form class="ask" onsubmit={send}>
      <input class="input" bind:value={text} placeholder="Tell the coordinator what should happen…" aria-label="Message to the coordinator" />
      <button class="btn primary" type="submit" disabled={sending || !text.trim()}>
        {#if sending}<span class="spinner"></span>{/if} Send
      </button>
    </form>
  </div>
{:else}
  <div class="card off">
    <div class="ico"><Network size={16} /></div>
    <div class="grow">
      <div class="name">No coordinator</div>
      <div class="preview">An agent that hands out work to other agents, tidies up finished ones and reports once a day.</div>
    </div>
    <button class="btn" onclick={settings}>Set up…</button>
  </div>
{/if}

<style>
  .coord {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 14px;
    border-color: color-mix(in srgb, var(--violet) 40%, var(--border));
    background: color-mix(in srgb, var(--violet) 6%, var(--bg-2));
  }
  .off {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 14px;
    border-style: dashed;
    background: transparent;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .head {
    gap: 8px;
  }
  .ico {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 7px;
    background: var(--violet-soft);
    color: var(--violet);
  }
  .off .ico {
    background: var(--bg-3);
    color: var(--text-3);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .name {
    flex: 0 1 auto;
    min-width: 0;
    font-weight: 600;
  }
  .preview {
    color: var(--text-2);
  }
  /* The name gives way last. */
  .head .faint {
    flex: 0 1000 auto;
    font-size: var(--fs-sm);
  }
  .bad {
    color: var(--red);
  }
  .pill {
    flex: none;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--bg-3);
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 500;
  }
  .pill[data-state='working'],
  .pill[data-state='paused'] {
    background: var(--blue-soft);
    color: var(--blue);
  }
  .pill[data-state='needs'] {
    background: var(--amber-soft);
    color: var(--amber);
  }
  .pill[data-state='error'] {
    background: var(--red-soft);
    color: var(--red);
  }
  .pill[data-state='review'] {
    background: var(--green-soft);
    color: var(--green);
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .stats b {
    color: var(--text);
    font-weight: 600;
  }
  .stats .needs,
  .stats .needs b {
    color: var(--amber);
  }
  .ask {
    display: flex;
    gap: 8px;
  }
  .ask .input {
    flex: 1;
    min-width: 0;
  }
  @media (max-width: 640px) {
    .head {
      flex-wrap: wrap;
      row-gap: 2px;
    }
    .coord > .row,
    .off {
      flex-wrap: wrap;
    }
    .coord > .row > .grow,
    .off > .grow {
      flex-basis: calc(100% - 38px);
    }
  }
</style>
