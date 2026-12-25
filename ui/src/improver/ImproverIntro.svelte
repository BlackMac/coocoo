<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { router } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import { cost } from '../lib/format';
  import type { ImproverCosts, ImproverExample, ImproverHosts, ImproverMode, ImproverPost } from '../lib/protocol';
  import IntroDialog from '../components/IntroDialog.svelte';
  import ModelPicker from '../components/ModelPicker.svelte';
  import { browserZone } from '../components/ScheduleDialog.svelte';
  import { Plus, X } from '../lib/icons';
  import IntroPicture from './IntroPicture.svelte';
  import Post from './ImproverPost.svelte';
  import { examplePost, type ExamplePost } from './example';
  import { ownExample } from './own-example.svelte';
  import { improverSetup, MEASURED, MODES, NO_LOCK } from './setup';

  // What the Improver is for, an example from the user's own numbers, and switching it on.

  const SAMPLE: ExamplePost = {
    kind: 'finding',
    title: 'Everyone stumbled over the same line in the guide',
    metric: { value: '3 of 3', label: 'agents failed at their first try' },
    text: 'The command for the monthly report was missing the month. I put a corrected line into your inbox; you decide.',
  };

  const hostId = untrack(() => fleet.improverHost);
  const { home, record, seed } = untrack(() => improverSetup(hostId));
  // On already: nothing to switch on.
  const isOn = untrack(() => fleet.improverRoles.length > 0 || Object.values(fleet.improvers).some((s) => s.moving));
  const steps = isOn ? 2 : 3;
  const zone = record?.timezone ?? browserZone;

  let step = $state(0);
  /** Fixed when its step comes: it does not change under the reader's eyes. */
  let example = $state<ImproverExample | null>();
  const own = $derived(example ? examplePost(example) : undefined);
  const post = $derived<ImproverPost>({ ...(own ?? SAMPLE), id: 'example', at: 0 });

  let mode = $state<ImproverMode>(seed.mode);
  let times = $state([...seed.times]);
  let model = $state(seed.model);
  let host = $state(seed.host);
  let hosts = $state<ImproverHosts>();
  let hostsError = $state('');
  let costs = $state<ImproverCosts>();
  let busy = $state(false);
  let error = $state('');

  const choosable = $derived((hosts?.hosts.length ?? 0) > 1);
  const modelHost = $derived((host === 'auto' ? hosts?.automatic?.hostId : host) || hostId);
  const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
  const refreshModels = () => fleet.refreshModels(modelHost).catch(() => {});

  void ownExample.load().catch(() => {});

  $effect(() => {
    if (step !== 2) return;
    void refreshModels();
  });
  $effect(() => {
    if (step !== 2) return;
    let current = true;
    fleet.call('improver.hosts', { model: model || undefined }, hostId, 120_000).then(
      (h) => current && ([hosts, hostsError] = [h, '']),
      (e) => current && (hostsError = said(e)),
    );
    return () => (current = false);
  });
  $effect(() => {
    if (step !== 2 || !home) return;
    let again: ReturnType<typeof setTimeout>;
    const addUp = () =>
      fleet.improverCosts(hostId).then(
        (c) => {
          costs = c;
          if (c.refreshing) again = setTimeout(addUp, 3000);
        },
        () => {},
      );
    addUp();
    return () => clearTimeout(again);
  });

  const ownRound = $derived(costs?.lastRound && costs.lastRound.own + costs.lastRound.agents);
  function month(perRound: number): string {
    const sum = perRound * times.length * 30;
    return sum < 10 ? cost(sum) : `$${Math.round(sum)}`;
  }

  async function onnext() {
    if (step === 0) example = ownExample.found;
    if (step < steps - 1) return void step++;
    if (isOn) return ui.submitDialog();
    if (!times.length || times.some((t) => !/^\d{2}:\d{2}$/.test(t))) return void (error = 'Pick the times of its rounds.');
    busy = true;
    error = '';
    try {
      await fleet.setImprover(hostId, { enabled: true, mode, times, timezone: record ? undefined : zone, model: model || undefined, host: choosable ? host : undefined });
      ui.submitDialog();
      ui.toast('success', 'The Improver is on', `Its rounds are at ${times.join(' and ')}. What it finds appears here.`);
      router.go({ name: 'improver' });
    } catch (e) {
      error = said(e);
    } finally {
      busy = false;
    }
  }
</script>

<IntroDialog
  title={['New: the Improver', 'What it would tell you', 'Switch it on?'][step]}
  {step}
  {steps}
  {busy}
  choice={step === 2}
  next={step === 2 ? 'Switch on' : step === steps - 1 ? 'Done' : 'Next'}
  {onnext}
>
  {#if step === 0}
    <IntroPicture />
    <h3>It finds what keeps going wrong, suggests a fix, and checks whether it helped.</h3>
    <p>The Improver looks after the work in all your projects. {isOn ? 'It is on.' : 'It is off until you switch it on.'}</p>
  {:else if step === 1}
    <h3>{own ? 'This is from your own Coocoo' : 'This is what it sounds like'}</h3>
    <Post {post} demo={own ? { where: example?.hosts.join(', ') ?? '' } : { label: 'Example', where: 'a test project' }} />
    {#if own}
      <p>
        {#if own.kind === 'result'}
          This one got better with the update, not through the Improver. It looks for what is still going wrong, and tells you in posts like this.
        {:else}
          The Improver looks for things like this, suggests what could help, and tells you in posts like this one.
        {/if}
      </p>
      <p>Counted from the last {example?.days} days on your hosts, without a model and at no cost.</p>
    {:else}
      <p>
        This example is not from your data.
        {example === undefined ? 'Your own numbers are still being counted; have another look in a minute.' : 'Your own numbers do not show anything as clear right now.'}
      </p>
    {/if}
  {:else}
    <fieldset class="modes" disabled={busy}>
      <legend>What it may do</legend>
      {#each MODES as m (m.id)}
        <label class:on={mode === m.id}>
          <input type="radio" name="mode" value={m.id} bind:group={mode} />
          <span><b>{m.label}</b><span class="hint">{m.text}</span></span>
        </label>
      {/each}
      <span class="hint">{NO_LOCK}</span>
    </fieldset>
    <div class="row">
      <fieldset class="field" disabled={busy}>
        <span>Rounds at</span>
        <div class="times">
          {#each times as _, i (i)}
            <span class="time">
              <input class="input" type="time" bind:value={times[i]} aria-label="Round {i + 1}" required />
              {#if times.length > 1}
                <button class="btn ghost icon sm" type="button" title="Remove" aria-label="Remove round {i + 1}" onclick={() => times.splice(i, 1)}><X size={13} /></button>
              {/if}
            </span>
          {/each}
          {#if times.length < 6}<button class="btn icon sm" type="button" title="Add a round" aria-label="Add a round" onclick={() => times.push('12:00')}><Plus size={13} /></button>{/if}
        </div>
      </fieldset>
      <div class="field">
        <span>Model</span>
        <ModelPicker models={fleet.models[modelHost] ?? []} value={model} onselect={(v) => (model = v)} onopen={refreshModels} defaultLabel="Default" variant="field" />
      </div>
    </div>
    {#if choosable && hosts}
      <label class="field">
        <span>Runs on</span>
        <select class="select" bind:value={host} disabled={busy}>
          <option value="auto" disabled={!hosts.automatic}>Automatic{hosts.automatic ? ` (now ${hosts.automatic.hostName})` : ''}</option>
          {#each hosts.hosts as h (h.hostId)}<option value={h.hostId} disabled={!!h.unavailable && host !== h.hostId}>{h.name}{h.unavailable ? ' (not available)' : ''}</option>{/each}
        </select>
        <span class="hint">{host === 'auto' ? (hosts.automatic?.why ?? 'No host is available now.') : (hosts.hosts.find((h) => h.hostId === host)?.unavailable ?? 'It stays there until you pick another one.')}</span>
      </label>
    {:else if hostsError}
      <span class="hint err">The hosts could not be compared: {hostsError}</span>
    {/if}
    <div class="costs">
      <b>What it costs.</b> Off, nothing. On, every round uses your quota; one is skipped when nothing happened since the last. How much depends on the model and on how much goes on.
      {#if ownRound}
        Your last round came to <b>{cost(ownRound)}</b> at API prices, about {month(ownRound)} a month if every round were like it.
      {:else}
        {MEASURED.rounds} rounds measured in {MEASURED.when} came to {cost(MEASURED.from)} to {cost(MEASURED.to)} each at API prices. With {times.length === 1 ? 'one round' : `${times.length} rounds`} a day that
        would be <b>{month(MEASURED.from)} to {month(MEASURED.to)} a month</b>; yours can be less or more.
      {/if}
      Work it sets going comes on top. Its page shows what yours really cost.
    </div>
    {#if error}<p class="err" role="alert">Could not switch it on: {error}</p>{/if}
  {/if}
</IntroDialog>

<style>
  h3 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.012em;
    text-wrap: balance;
  }
  p {
    margin: 0;
    color: var(--text-2);
    font-size: 14px;
    line-height: 1.5;
  }
  fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  .modes {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  legend {
    padding: 0 0 5px;
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 500;
  }
  .modes label {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    padding: 9px 10px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    cursor: pointer;
  }
  .modes label.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .modes input {
    margin: 2px 0 0;
    accent-color: var(--accent);
  }
  .modes label span {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  b {
    color: var(--text);
    font-weight: 500;
  }
  .hint {
    color: var(--text-2);
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .times,
  .time {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .time {
    flex-wrap: nowrap;
  }
  .time .input {
    width: 104px;
    padding: 0 6px;
  }
  .costs {
    padding: 11px 13px;
    border-radius: var(--r);
    background: var(--bg-2);
    color: var(--text-2);
    line-height: 1.5;
  }
  .err {
    color: var(--red);
  }
  @media (max-width: 640px) {
    .row {
      grid-template-columns: 1fr;
    }
  }
</style>
