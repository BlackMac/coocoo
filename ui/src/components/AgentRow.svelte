<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { ago, cost, modelName } from '../lib/format';
  import { href } from '../lib/router.svelte';
  import { agentState, unnamed } from '../lib/status';
  import { now } from '../lib/clock.svelte';
  import type { AgentSummary } from '../lib/protocol';
  import { GitBranch, Network, Users } from '../lib/icons';
  import { OPERATION_LABEL, agentGit } from '../lib/git.svelte';
  import RoleChip from './RoleChip.svelte';
  import StatusDot from './StatusDot.svelte';
  import WaitText from './WaitText.svelte';
  import DiffCount from './DiffCount.svelte';
  import HostDot from './HostDot.svelte';
  import PrBadge from './PrBadge.svelte';
  import PersonaAvatar from './PersonaAvatar.svelte';
  import { parseError } from '../lib/providerError';

  let { agent: a, showProject = true }: { agent: AgentSummary; showProject?: boolean } = $props();

  const st = $derived(agentState(a));
  const project = $derived(fleet.project(a.hostId, a.projectId));
  const host = $derived(fleet.host(a.hostId));
  const line2 = $derived(st === 'error' && a.error ? parseError(a.error).title : (a.preview ?? ''));
  const coordinator = $derived(a.role === 'coordinator');
  const byCoordinator = $derived(!!a.parentId && fleet.coordinator(a.hostId, a.projectId)?.agentId === a.parentId);
  const git = $derived(agentGit(a, project, []));
  const gitTitle = $derived.by(() => {
    if (!git) return '';
    const parts = [`${git.kind === 'checkout' ? 'Project checkout' : `Worktree ${git.wt.path}`} on ${git.label}`];
    if (git.against) parts.push(`${git.ahead} ahead, ${git.behind} behind ${git.against}`);
    if (git.merged) parts.push('fully merged');
    if (git.operation) parts.push(`${OPERATION_LABEL[git.operation]} in progress`);
    if (git.pr) parts.push(`PR #${git.pr.number} ${git.pr.state}`);
    if (git.conflicts) parts.push(`${git.conflicts} conflicted`);
    if (git.dirty) parts.push(`${git.dirty} uncommitted`);
    return parts.join(' · ');
  });
</script>

<a class="arow" data-state={st} href={href({ name: 'agent', host: a.hostId, id: a.id })}>
  <span class="c-dot" class:coord={coordinator} title={coordinator ? 'Coordinator' : undefined}>
    {#if coordinator}<Network size={14} />{:else}<StatusDot state={st} agent={a} />{/if}
  </span>
  <span class="c-main">
    <span class="title" class:unread={a.unread}>
      {#if coordinator}<StatusDot state={st} size={7} agent={a} />{/if}
      <span class="ellipsis" title={fleet.nameOf(a)}>{fleet.nameOf(a)}</span>
      <RoleChip agent={a} />
      {#if a.pendingRequests}<span class="badge">{a.pendingRequests}</span>{/if}
    </span>
    {#if a.wait && st === 'working'}
      <span class="preview waits"><WaitText wait={a.wait} host={a.hostId} /></span>
    {:else if st === 'paused'}
      <span class="preview ellipsis">{fleet.stateLabel(a)} · {a.paused!.reserve ? 'little left of' : 'limit of'} {a.paused!.provider}</span>
    {:else}
      <span class="preview ellipsis" class:err={st === 'error'}>{byCoordinator ? (line2 ? `started by Coordinator · ${line2}` : 'started by Coordinator') : line2 || ' '}</span>
    {/if}
  </span>
  <span class="c-where">
    {#if showProject}
      {#if project?.persona}
        <span class="proj persona" title="{project.persona.name} · project {project.name}">
          <PersonaAvatar {project} size={14} /><span class="ellipsis">{project.persona.name}</span>
        </span>
      {:else}
        <!-- A coordinator without a name of its own is called after the project already. -->
        {#if !unnamed(a, project?.name)}<span class="ellipsis proj">{project?.name ?? a.cwd.split('/').pop()}</span>{/if}
      {/if}
    {/if}
    <span class="chip host"><HostDot online={host?.online ?? false} size={5} />{host?.name ?? a.hostId}</span>
  </span>
  <span class="c-branch">
    {#if git}
      <span class="chip mono" class:faint-chip={git.kind === 'checkout'} title={gitTitle}>
        <GitBranch size={11} /><span class="ellipsis" class:detached={git.detached}>{git.label}</span>
        {#if git.operation || git.conflicts}<span class="g-bad">⚠</span>{/if}
        {#if git.merged && git.pr?.state !== 'merged'}<span class="g-ok">✓</span>{/if}
        {#if (git.unpushed ?? git.ahead) && !git.merged}<span>↑{git.unpushed ?? git.ahead}</span>{/if}
        {#if git.behind && !git.merged}<span class="g-warn">↓{git.behind}</span>{/if}
        {#if git.pr}<PrBadge pr={git.pr} />{/if}
      </span>
    {:else if a.worktree}
      <span class="chip mono" title="Worktree {a.worktree.path} (from {a.worktree.base})"><GitBranch size={11} /><span class="ellipsis">{a.worktree.branch}</span></span>
    {/if}
  </span>
  <span class="c-todo">
    {#if a.todos && a.todos.total}
      <span class="todo">
        <span class="tn num">{a.todos.done}/{a.todos.total}</span>
        <span class="progress" class:done={a.todos.done === a.todos.total}><i style:width="{(a.todos.done / a.todos.total) * 100}%"></i></span>
      </span>
      {#if a.todos.current}<span class="cur ellipsis" title={a.todos.current}>{a.todos.current}</span>{/if}
    {/if}
  </span>
  <span class="c-diff">
    {#if a.diff && (a.diff.additions || a.diff.deletions)}<DiffCount add={a.diff.additions} del={a.diff.deletions} />{/if}
  </span>
  <span class="c-meta num">
    {#if a.subagents}<span class="sub" title="{a.subagents} running subagents"><Users size={11} />{a.subagents}</span>{/if}
    {#if a.contextPercent != null}
      <span class="ctx" title="Context used · {modelName(a.model)}" class:hot={a.contextPercent >= 80}>{Math.round(a.contextPercent)}%</span>
    {/if}
    <span class="cost">{cost(a.costUsd)}</span>
  </span>
  <span class="c-time num" title={new Date(a.lastActivityAt).toLocaleString()}>{ago(a.lastActivityAt, now.value)}</span>
</a>

<style>
  .arow {
    display: grid;
    grid-template-columns: 14px minmax(200px, 1fr) 110px 150px 140px 76px 104px 30px;
    align-items: center;
    gap: 12px;
    min-height: 48px;
    padding: 6px 12px;
    border-radius: var(--r);
    color: var(--text);
    transition: background var(--t-fast) var(--ease);
  }
  .arow:hover {
    background: var(--bg-hover);
  }
  .arow:focus-visible {
    outline-offset: -2px;
  }
  .c-dot {
    display: flex;
    justify-content: center;
  }
  .c-dot.coord {
    color: var(--violet);
  }
  .c-main {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    font-weight: 450;
  }
  .title.unread {
    font-weight: 600;
  }
  .preview {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .waits {
    align-self: flex-start;
    max-width: 100%;
  }
  .preview.err {
    color: var(--red);
  }
  .c-where {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 3px;
    min-width: 0;
  }
  .proj {
    max-width: 100%;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .persona {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }
  .host {
    height: 18px;
  }
  .c-branch {
    min-width: 0;
  }
  .c-branch .chip {
    max-width: 100%;
  }
  .faint-chip {
    background: transparent;
    color: var(--text-3);
  }
  .c-branch .chip > span:not(.ellipsis) {
    flex: none;
  }
  .detached {
    font-style: italic;
  }
  .g-warn {
    color: var(--amber);
  }
  .g-bad {
    color: var(--red);
  }
  .g-ok {
    color: var(--green);
  }
  .c-todo {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .todo {
    display: flex;
    align-items: center;
    gap: 7px;
  }
  .tn {
    font-size: var(--fs-xs);
    color: var(--text-2);
    min-width: 26px;
  }
  .todo .progress {
    flex: 1;
    max-width: 90px;
  }
  .todo .progress > i {
    background: var(--accent);
  }
  .todo .progress.done > i {
    background: var(--green);
  }
  .cur {
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .c-diff {
    display: flex;
    justify-content: flex-end;
  }
  .c-meta {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 9px;
    color: var(--text-2);
    font-size: var(--fs-xs);
  }
  .sub {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--violet);
  }
  .ctx.hot {
    color: var(--amber);
  }
  .cost {
    min-width: 36px;
    text-align: right;
  }
  .c-time {
    color: var(--text-3);
    font-size: var(--fs-xs);
    text-align: right;
  }

  @container (max-width: 900px) {
    .arow {
      grid-template-columns: 14px minmax(160px, 1fr) 110px 140px 76px 100px 30px;
    }
    .c-todo {
      display: none;
    }
  }
  @container (max-width: 820px) {
    .arow {
      grid-template-columns: 14px minmax(140px, 1fr) 120px 84px 34px;
    }
    .c-branch,
    .c-meta {
      display: none;
    }
  }
  @container (max-width: 560px) {
    .arow {
      grid-template-columns: 12px minmax(0, 1fr) auto;
      gap: 10px;
      padding: 8px 10px;
    }
    .c-where,
    .c-diff {
      display: none;
    }
  }
</style>
