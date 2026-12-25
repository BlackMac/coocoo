<script lang="ts">
  import { namedRole } from '../lib/status';

  // Beside the name of an agent: that it is a coordinator, or the Fleet Coordinator. Nothing for
  // other agents, and nothing for one whose name says it.
  let { agent }: { agent: Parameters<typeof namedRole>[0] } = $props();

  const role = $derived(namedRole(agent).role);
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
