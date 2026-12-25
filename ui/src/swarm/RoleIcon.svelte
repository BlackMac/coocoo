<script lang="ts">
  // A role's shape in its colour, as on the canvas.
  import type { Role } from './model';
  import { SHAPES } from './shapes';

  let { role, size = 11 }: { role: Role; size?: number } = $props();

  const look = $derived(SHAPES[role]);
</script>

<svg width={size} height={size} viewBox="-1.25 -1.25 2.5 2.5" aria-hidden="true" style:color="var(--sw-{role})">
  {#if look.corners}<polygon points={look.corners.map((c) => c.join(',')).join(' ')} fill="currentColor" />
  {:else if look.hole}<circle r="0.72" fill="none" stroke="currentColor" stroke-width="0.55" />
  {:else}<circle r="1" fill="currentColor" />{/if}
</svg>

<style>
  svg {
    flex: none;
  }
</style>
