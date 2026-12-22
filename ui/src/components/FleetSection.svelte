<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import { href } from '../lib/router.svelte';
  import type { FleetHost, FleetRole } from '../lib/protocol';
  import { TriangleAlert } from '../lib/icons';

  // The Fleet Coordinator part of a coordinator's settings: the switch, which hosts follow it, and
  // who has the role when it is another one. There is one at most; when two met, both are shown
  // and the user switches one off.
  let { hostId, projectId, available, on = $bindable() }: { hostId: string; projectId: string; available: boolean; on: boolean } = $props();

  const known = $derived(fleet.fleets[hostId]);
  const mine = (r: FleetRole) => r.hostId === hostId && r.projectId === projectId;
  const isOn = $derived(!!known?.role && mine(known.role));
  const others = $derived(fleet.fleetRoles.filter((r) => !mine(r)));
  const hostName = (id: string, fallback = id) => fleet.host(id)?.name ?? fallback;
  /** Hosts this client sees that the coordinator's host has no link to. */
  const unlinked = $derived(
    isOn ? fleet.hostList.filter((h) => h.id !== hostId && !known?.hosts?.some((x) => x.hostId === h.id)) : [],
  );
  let busy = $state(false);

  const STATE: Record<FleetHost['state'], string> = {
    joined: 'follows it',
    offline: 'offline, joins when it is back',
    outdated: 'Coocoo there is too old, update it',
    conflict: 'follows another one',
    error: 'error',
  };

  async function end(r: FleetRole) {
    busy = true;
    try {
      await fleet.endFleetRole(r);
    } catch (err) {
      ui.error('Could not switch it off', err);
    } finally {
      busy = false;
    }
  }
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

  {#each others as r (`${r.hostId}:${r.agentId}`)}
    {@const reachable = !!fleet.host(r.hostId)?.online}
    <div class="note" class:warn={isOn}>
      <TriangleAlert size={14} />
      <span class="grow">
        {isOn ? 'There are two: ' : ''}<a href={href({ name: 'agent', host: r.hostId, id: r.agentId })} onclick={() => (ui.dialog = null)}>{r.projectName}</a>
        on {hostName(r.hostId, r.hostName)} is the Fleet Coordinator{isOn ? ' too' : ''}{reachable ? '' : ', which cannot be reached now'}.
        {isOn ? 'Each leads only the hosts that follow it. Switch one of them off.' : 'There is only one: switch it off first.'}
      </span>
      <button class="btn sm" type="button" disabled={busy} onclick={() => end(r)} title={reachable ? undefined : 'The hosts here no longer follow it'}>
        {reachable ? 'Switch off' : 'Release'}
      </button>
    </div>
  {/each}

  {#if isOn}
    <ul class="hosts">
      {#each known?.hosts ?? [] as h (h.hostId)}
        <li data-state={h.state}>
          <i></i><span class="n">{hostName(h.hostId, h.name)}</span>
          <span class="muted">{h.state === 'error' ? h.error : h.other ? `follows ${h.other.projectName}` : STATE[h.state]}</span>
        </li>
      {/each}
      {#each unlinked as h (h.id)}
        <li data-state="offline"><i></i><span class="n">{h.name}</span><span class="muted">not linked to {hostName(hostId)}, add it there</span></li>
      {/each}
    </ul>
  {/if}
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
  .note {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--r-md, 6px);
    background: var(--bg-2);
    font-size: var(--fs-sm);
  }
  .note.warn {
    background: var(--amber-soft);
  }
  .note :global(svg) {
    flex: none;
    color: var(--amber);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .hosts {
    display: flex;
    flex-direction: column;
    gap: 3px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--fs-sm);
  }
  li {
    display: flex;
    align-items: baseline;
    gap: 7px;
  }
  li i {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-3);
  }
  li[data-state='joined'] i {
    background: var(--green);
  }
  li:is([data-state='conflict'], [data-state='outdated'], [data-state='error']) i {
    background: var(--amber);
  }
  .n {
    font-weight: 500;
  }
  .muted {
    color: var(--text-2);
  }
</style>
