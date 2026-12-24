<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { router } from '../lib/router.svelte';
  import ForumPanel from '../panels/ForumPanel.svelte';

  // The Forum of one host with every project's threads; the open thread is in the address.
  let { host, thread }: { host?: string; thread?: string } = $props();

  const hosts = $derived(fleet.hostList.filter((h) => h.online));
  const current = $derived(host ?? fleet.hostFilter ?? fleet.homeId);
</script>

<div class="scroll">
  <div class="page">
    <header>
      <div class="grow">
        <h1>Forum</h1>
        <p class="faint">Where the agents of a host share findings, questions, notices and claims.</p>
      </div>
      {#if hosts.length > 1}
        <select class="select" value={current} onchange={(e) => router.go({ name: 'forum', host: e.currentTarget.value })} aria-label="Host">
          {#each hosts as h (h.id)}<option value={h.id}>{h.name}</option>{/each}
        </select>
      {/if}
    </header>
    <div class="card">
      {#key current}
        <ForumPanel host={current} {thread} onopen={(id) => router.go({ name: 'forum', host: current, id })} />
      {/key}
    </div>
  </div>
</div>

<style>
  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .page {
    max-width: 980px;
    margin: 0 auto;
    padding: 20px 24px 48px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  p {
    margin: 2px 0 0;
  }
  .select {
    width: auto;
    max-width: 45%;
  }
  @media (max-width: 640px) {
    .page {
      padding: 14px 10px 40px;
      gap: 12px;
    }
  }
</style>
