<script lang="ts">
  import { Check, Network } from '../lib/icons';
</script>

<!-- What working with a coordinator looks like, as one invented exchange. -->
<figure>
  <figcaption>Example</figcaption>
  <p class="you">The checkout is slow on phones, and the invoices need our new logo.</p>
  <div class="it">
    <span class="ico"><Network size={15} /></span>
    <div class="says">
      <p>Two agents are on it.</p>
      <ul>
        <li><i class="busy"></i><span>Checkout on phones</span><small>working</small></li>
        <li><Check size={13} strokeWidth={3} /><span>Logo on invoices</span><small>done</small></li>
      </ul>
      <p>One thing to decide: should old invoices get the new logo too?</p>
      <div class="answers"><span>Only new ones</span><span>All of them</span></div>
    </div>
  </div>
</figure>

<style>
  figure {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin: 0;
    padding: 12px 14px 14px;
    border-radius: var(--r-lg);
    background: var(--bg-2);
    line-height: 1.45;
  }
  figcaption {
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 500;
  }
  p {
    margin: 0;
  }
  .you {
    align-self: flex-end;
    max-width: 85%;
    padding: 8px 12px;
    border-radius: 12px 12px 3px 12px;
    background: var(--accent-soft);
  }
  .it {
    display: flex;
    gap: 9px;
  }
  .ico {
    flex: none;
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border-radius: 7px;
    background: var(--violet-soft);
    color: var(--violet);
  }
  .says {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 3px;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg-1);
  }
  li {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 7px 10px;
    color: var(--green);
  }
  li + li {
    border-top: 1px solid var(--border-strong);
  }
  li span {
    flex: 1;
    color: var(--text);
  }
  small {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .busy {
    width: 7px;
    height: 7px;
    margin: 0 3px;
    border-radius: 50%;
    background: var(--blue);
  }
  .answers {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .answers span {
    padding: 4px 10px;
    border: 1px solid var(--border-strong);
    border-radius: 99px;
    background: var(--bg-1);
  }
</style>
