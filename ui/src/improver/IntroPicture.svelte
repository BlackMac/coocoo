<script lang="ts">
  import { Check, Sprout } from '../lib/icons';
</script>

<figure>
  <svg viewBox="0 0 520 150" role="img" aria-label="A tangled line goes through the Improver and comes out straight, with a check mark at its end">
    <g fill="none" stroke-linecap="round" stroke-width="6">
      <path
        class="tangle"
        d="M22 78C52 78 60 30 92 34s26 78-6 74-20-72 22-74 60 66 26 78-62-46-16-64 74 6 56 38-24-8 24-8h8"
      />
      <path class="straight" d="M314 78H448" />
    </g>
    <circle class="improver" cx="260" cy="78" r="52" />
    <g class="icon" transform="translate(228 46)"><Sprout size={64} strokeWidth={1.7} /></g>
    <circle class="end" cx="470" cy="78" r="22" />
    <g class="check" transform="translate(456 64)"><Check size={28} strokeWidth={3.4} /></g>
  </svg>
  <figcaption aria-hidden="true"><span>Keeps going wrong</span><span>Suggested, then checked</span></figcaption>
</figure>

<style>
  figure {
    margin: 0;
    padding: 14px 8px 12px;
    border-radius: var(--r-lg);
    background: var(--bg-2);
  }
  svg {
    display: block;
    width: 100%;
    height: auto;
  }
  .tangle {
    stroke: var(--red);
  }
  .straight {
    stroke: var(--green);
  }
  .improver {
    fill: var(--accent);
  }
  .end {
    fill: var(--green);
  }
  .icon {
    color: #fff;
  }
  .check {
    color: var(--bg);
  }
  figcaption {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 12px 0;
    color: var(--text-2);
    font-weight: 500;
  }
</style>
