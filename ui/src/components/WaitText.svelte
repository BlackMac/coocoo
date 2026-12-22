<script lang="ts">
  import type { ToolWait } from '../lib/protocol';
  import { seconds } from '../lib/clock.svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { clock } from '../lib/format';
  import { describeWait } from '../lib/wait';

  // "Waiting for `cargo test` 2:14" on one line. Too little room shortens what it waits for,
  // never the time. `total`: the wait is over and took this long (ms).
  let { wait, host, total }: { wait: ToolWait; host: string | undefined; total?: number } = $props();

  const d = $derived(describeWait(wait, (t) => fleet.awaited(host, t), total != null));
</script>

<span class="wt">
  <span class="ellipsis">{d.lead}{#if d.what}{' '}<span class:mono={d.code} class:what={d.code}>{d.what}</span>{/if}{#if d.note}{' '}{d.note}{/if}</span>
  <span class="time num">{clock(total ?? seconds.value - wait.since)}</span>
</span>

<style>
  .wt {
    display: flex;
    align-items: baseline;
    gap: 7px;
    min-width: 0;
  }
  .what {
    font-size: 0.94em;
  }
  .time {
    flex: none;
    margin-left: auto;
  }
</style>
