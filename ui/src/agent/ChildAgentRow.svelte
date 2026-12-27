<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { ago, modelName } from '../lib/format';
  import { href } from '../lib/router.svelte';
  import { agentState } from '../lib/status';
  import { now } from '../lib/clock.svelte';
  import { ui } from '../lib/ui.svelte';
  import type { AgentSummary } from '../lib/protocol';
  import { GitBranch } from '../lib/icons';
  import RoleChip from '../components/RoleChip.svelte';
  import StatusDot from '../components/StatusDot.svelte';

  // One Coocoo agent another agent started (its `parentId`) or handed work to: live state, its current task, model
  // and branch. A click opens its own chat; on phones the chat pane, not this panel.
  // `reports`: the other agent is owed its report (it works for that one).
  let { a, reports = false }: { a: AgentSummary; reports?: boolean } = $props();

  const st = $derived(agentState(a));
  const label = $derived(a.status === 'starting' && !a.paused ? 'Starting' : fleet.stateLabel(a));
  const line = $derived(a.task?.text ?? a.todos?.current ?? a.preview ?? '');
</script>

<a class="child" data-state={st} href={href({ name: 'agent', host: a.hostId, id: a.id })} onclick={() => (ui.mobilePane = 'chat')} title="Open its chat">
  <span class="st"><StatusDot state={st} size={7} agent={a} /></span>
  <span class="main">
    <span class="line">
      <span class="name ellipsis" class:unread={a.unread} title={fleet.nameOf(a)}>{fleet.nameOf(a)}</span>
      <RoleChip agent={a} />
      {#if a.pendingRequests}<span class="badge">{a.pendingRequests}</span>{/if}
      {#if reports}<span class="reports" title="It reports back when it is done">reports back</span>{/if}
      <span class="state">{label}</span>
    </span>
    {#if line}<span class="task ellipsis" title={line}>{line}</span>{/if}
    <span class="meta num">
      <span class="mono ellipsis model" title={a.model}>{modelName(a.model)}</span>
      {#if a.worktree}<span class="branch mono" title="Worktree {a.worktree.path} (from {a.worktree.base})"><GitBranch size={10} /><span class="ellipsis">{a.worktree.branch}</span></span>{/if}
      <span class="when" title={new Date(a.lastActivityAt).toLocaleString()}>{ago(a.lastActivityAt, now.value)}</span>
    </span>
  </span>
</a>

<style>
  .child {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    width: 100%;
    padding: 5px 6px;
    border-radius: var(--r-sm);
    color: var(--text-2);
    font-size: var(--fs-xs);
    text-decoration: none;
  }
  .child:hover {
    background: var(--bg-hover);
  }
  .st {
    display: grid;
    place-items: center;
    width: 14px;
    height: 17px;
    flex: none;
  }
  .main {
    display: flex;
    flex-direction: column;
    gap: 1px;
    flex: 1;
    min-width: 0;
  }
  .line {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    line-height: 17px;
  }
  .name {
    min-width: 0;
    color: var(--text);
    font-weight: 500;
  }
  .name.unread {
    font-weight: 600;
  }
  .state {
    flex: none;
    margin-left: auto;
    color: var(--text-3);
  }
  .reports {
    flex: none;
    color: var(--text-3);
  }
  [data-state='working'] .state,
  [data-state='paused'] .state {
    color: var(--blue);
  }
  [data-state='needs'] .state {
    color: var(--amber);
  }
  [data-state='error'] .state {
    color: var(--red);
  }
  .task {
    color: var(--text-2);
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    color: var(--text-3);
    line-height: 16px;
  }
  .model {
    min-width: 0;
  }
  .branch {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    min-width: 0;
  }
  .when {
    flex: none;
    margin-left: auto;
  }
</style>
