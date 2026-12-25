<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import type { AgentSummary } from '../lib/protocol';
  import { namedRole } from '../lib/status';

  // Beside the name of an agent: that it is a coordinator, or the Fleet Coordinator. A title alone
  // proves nothing. Nothing for other agents, and nothing for one that is called by its role.
  let { agent }: { agent: AgentSummary } = $props();

  const role = $derived(namedRole(agent, fleet.project(agent.hostId, agent.projectId)?.name).role);
</script>

{#if role}<span class="role">{role}</span>{/if}

<style>
  .role {
    flex: none;
    padding: 0 6px;
    border-radius: 99px;
    background: var(--violet-soft);
    color: var(--violet);
    font-size: var(--fs-xs);
    font-weight: 500;
    line-height: 17px;
    white-space: nowrap;
  }
</style>
