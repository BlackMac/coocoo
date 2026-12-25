<script lang="ts">
  import type { ToolWait } from '../lib/protocol';
  import { seconds } from '../lib/clock.svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { clock } from '../lib/format';
  import { describeWait } from '../lib/wait';

  // "Waiting: test run, then the merge 2:14" or, without a reason, "Waiting for `cargo test` 2:14"
  // on one line. Too little room shortens the words, never the time or that only services are left. `total`: the wait is over and took this long (ms).
  let { wait, host, total }: { wait: ToolWait; host: string | undefined; total?: number } = $props();

  const d = $derived(describeWait(wait, (t) => fleet.awaitedName(host, t), total != null));
</script>

<span class="wt">
  <span class="ellipsis">{d.lead}{#if d.what}{' '}<span class:mono={d.code} class:what={d.code}>{d.what}</span>{/if}{#if d.note && !d.keep}{' '}{d.note}{/if}</span>
  {#if d.note && d.keep}<span class="note">{d.note}</span>{/if}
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
  .note {
    flex: none;
    color: var(--amber);
  }
  .time {
    flex: none;
    margin-left: auto;
  }
</style>
