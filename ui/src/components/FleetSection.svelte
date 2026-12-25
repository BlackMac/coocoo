<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import type { FleetRole } from '../lib/protocol';
  import RoleReach from './RoleReach.svelte';

  // The Fleet Coordinator part of a coordinator's settings: the switch, which hosts follow it, and
  // who has the role when it is another one. There is one at most; when two met, both are shown
  // and the user switches one off.
  let { hostId, projectId, available, on = $bindable() }: { hostId: string; projectId: string; available: boolean; on: boolean } = $props();

  const known = $derived(fleet.fleets[hostId]);
  const mine = (r: FleetRole) => r.hostId === hostId && r.projectId === projectId;
  const isOn = $derived(!!known?.role && mine(known.role));
  const others = $derived(fleet.fleetRoles.filter((r) => !mine(r)));
  const hostName = (id: string, fallback = id) => fleet.host(id)?.name ?? fallback;
</script>

<fieldset class="fleet">
  <label class="switch">
    <input type="checkbox" bind:checked={on} disabled={!known || (!isOn && (!available || others.length > 0))} />
    <span>Fleet Coordinator</span>
  </label>
  <span class="hint">
    {#if !known}
      Coocoo on {hostName(hostId)} is too old for this; update it there.
    {:else}
      Leads the coordinators of all projects on {hostName(hostId)} and the hosts linked to it: you tell it what should happen anywhere. It may change
      their settings and rules, and answer their questions or pass them on to you. Secrets and permissions stay yours. Only you can switch this on or
      off.
    {/if}
  </span>

  <RoleReach {hostId} role="Fleet Coordinator" {isOn} {others} hosts={known?.hosts ?? []} end={(r) => fleet.endFleetRole(r)} />
</fieldset>

<style>
  .fleet {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
    margin: 0;
    padding: 12px;
    border: 1px solid color-mix(in srgb, var(--violet) 35%, var(--border));
    border-radius: var(--r-lg);
  }
</style>
