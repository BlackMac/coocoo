<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import { href } from '../lib/router.svelte';
  import type { FleetHost, FleetRole } from '../lib/protocol';
  import { TriangleAlert } from '../lib/icons';

  // A role that one agent of all linked hosts has at most (Fleet Coordinator, Improver): who else
  // has it, and which hosts follow the one on `hostId`.
  let {
    hostId,
    role,
    isOn,
    others,
    hosts,
    end,
  }: { hostId: string; role: string; isOn: boolean; others: FleetRole[]; hosts: FleetHost[]; end: (r: FleetRole) => Promise<void> } = $props();

  const hostName = (id: string, fallback = id) => fleet.host(id)?.name ?? fallback;
  /** Hosts this client sees that this one has no link to. */
  const unlinked = $derived(isOn ? fleet.hostList.filter((h) => h.id !== hostId && !hosts.some((x) => x.hostId === h.id)) : []);
  let busy = $state(false);

  const STATE: Record<FleetHost['state'], string> = {
    joined: 'follows it',
    offline: 'offline, joins when it is back',
    outdated: 'Coocoo there is too old, update it',
    conflict: 'follows another one',
    error: 'error',
  };

  async function endOther(r: FleetRole) {
    busy = true;
    try {
      await end(r);
    } catch (err) {
      ui.error('Could not switch it off', err);
    } finally {
      busy = false;
    }
  }
</script>

{#each others as r (`${r.hostId}:${r.agentId}`)}
  {@const reachable = !!fleet.host(r.hostId)?.online}
  <div class="note" class:warn={isOn}>
    <TriangleAlert size={14} />
    <span class="grow">
      {isOn ? 'There are two: ' : ''}<a href={href({ name: 'agent', host: r.hostId, id: r.agentId })} onclick={() => (ui.dialog = null)}>{r.projectName}</a>
      on {hostName(r.hostId, r.hostName)} is the {role}{isOn ? ' too' : ''}{reachable ? '' : ', which cannot be reached now'}.
      {isOn ? 'Each has only the hosts that follow it. Switch one of them off.' : 'There is only one: switch it off first.'}
    </span>
    <button class="btn sm" type="button" disabled={busy} onclick={() => endOther(r)} title={reachable ? undefined : 'The hosts here no longer follow it'}>
      {reachable ? 'Switch off' : 'Release'}
    </button>
  </div>
{/each}

{#if isOn && hosts.length + unlinked.length}
  <ul class="hosts">
    {#each hosts as h (h.hostId)}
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

<style>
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
