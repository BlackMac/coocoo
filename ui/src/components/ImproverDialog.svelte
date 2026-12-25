<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import { cost, dateTime } from '../lib/format';
  import type { CoordinatorRules, ImproverCost, ImproverCosts, ImproverMode, ModelInfo, ParamsOf } from '../lib/protocol';
  import Dialog from './Dialog.svelte';
  import ModelPicker from './ModelPicker.svelte';
  import RoleReach from './RoleReach.svelte';
  import { browserZone } from './ScheduleDialog.svelte';
  import { Play, Plus, X } from '../lib/icons';

  // Switches the Improver on or off and changes its settings. It runs on one host; which one is
  // settled when the dialog opens.
  const THINKING = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'];
  const MODES: { id: ImproverMode; label: string; text: string }[] = [
    { id: 'suggest', label: 'Only suggest', text: 'It puts cards into the inbox of the project concerned. You decide what becomes of them.' },
    {
      id: 'arrange',
      label: 'Arrange small things itself',
      text: "Only what is small, reversible and tested: a project's coordinator may take its order on directly, and that project's rules go first.",
    },
  ];

  const hostId = untrack(() => fleet.improverHost);
  const known = $derived(fleet.improvers[hostId]);
  const online = $derived(!!fleet.host(hostId)?.online);
  const hostName = $derived(fleet.host(hostId)?.name ?? hostId);
  const mine = $derived(known?.role?.hostId === hostId);
  const others = $derived(fleet.improverRoles.filter((r) => r.hostId !== hostId));
  const home = untrack(() => known?.home);
  const record = untrack(() => (home ? fleet.coordinator(hostId, home.projectId) : undefined));
  const agent = untrack(() => (record ? fleet.agent(hostId, record.agentId) : undefined));
  const wasOn = untrack(() => mine);
  const seed = {
    times: record ? [record.time, ...(record.moreTimes ?? [])] : ['08:00', '18:00'],
    mode: home?.mode ?? ('suggest' as ImproverMode),
    model: agent?.model ?? '',
    thinking: agent?.thinking ?? '',
  };

  let enabled = $state(wasOn);
  let times = $state([...seed.times]);
  let mode = $state<ImproverMode>(seed.mode);
  let model = $state(seed.model);
  let thinking = $state(seed.thinking);
  let busy = $state(false);
  let running = $state(false);
  const models = $derived<ModelInfo[]>(fleet.models[hostId] ?? []);
  let modelsError = $state('');
  let costs = $state<ImproverCosts | null>(null);
  let costsError = $state('');
  let rules = $state<CoordinatorRules | null>(null);
  let rulesText = $state('');
  let rulesError = $state('');
  const zone = record?.timezone ?? browserZone;
  const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

  function refreshModels() {
    fleet.refreshModels(hostId).then(
      () => (modelsError = ''),
      (e) => {
        if (!fleet.models[hostId]) modelsError = said(e);
      },
    );
  }
  $effect(refreshModels);

  $effect(() => {
    if (!home) return;
    fleet.call('improver.costs', undefined, hostId, 200_000).then(
      (c) => (costs = c),
      (e) => (costsError = said(e)),
    );
    fleet.coordinatorRules(hostId, home.projectId).then(
      (r) => {
        rules = r;
        rulesText = r.text;
      },
      (e) => (rulesError = said(e)),
    );
  });

  const sum = (c: ImproverCost) => c.own + c.agents;
  const share = (c: ImproverCost) =>
    c.agentCount ? `${cost(c.agents)} of it by ${c.agentCount} agent${c.agentCount === 1 ? '' : 's'} it started` : 'no agents started';

  /** What `improver.set` gets: everything when switching it on, else only what changed. */
  function changes(): ParamsOf<'improver.set'> | undefined {
    if (!enabled) return wasOn ? { enabled: false } : undefined;
    if (!wasOn) return { enabled: true, mode, times, timezone: record ? undefined : zone, model: model || undefined, thinking: thinking || undefined };
    const p: ParamsOf<'improver.set'> = {};
    if (mode !== seed.mode) p.mode = mode;
    if (times.join() !== seed.times.join()) p.times = times;
    if (model !== seed.model) p.model = model;
    if (thinking !== seed.thinking) p.thinking = thinking;
    return Object.keys(p).length ? p : undefined;
  }

  async function save(e?: SubmitEvent) {
    e?.preventDefault();
    if (busy) return;
    if (!times.length || times.some((t) => !/^\d{2}:\d{2}$/.test(t))) return ui.toast('error', 'Pick the times of its rounds');
    busy = true;
    try {
      const params = changes();
      if (params) await fleet.setImprover(hostId, params);
      if (home && rules && rulesText !== rules.text) rules = await fleet.saveCoordinatorRules(hostId, home.projectId, rulesText);
      ui.submitDialog();
    } catch (err) {
      ui.error('Could not save the Improver', err);
    } finally {
      busy = false;
    }
  }

  async function runNow() {
    if (!home) return;
    running = true;
    try {
      const c = await fleet.runCoordinator(hostId, home.projectId);
      if (c.lastRound?.outcome === 'started') ui.toast('success', 'Round started');
      else ui.toast('error', 'No round', c.lastRound?.message);
    } catch (err) {
      ui.error('Could not start the round', err);
    } finally {
      running = false;
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void save();
    }
  }
</script>

{#snippet amount(label: string, c: ImproverCost | undefined, none: string)}
  <div class="cost">
    <span class="hint">{label}</span>
    {#if c}
      <b>{cost(sum(c))}</b>
      <span class="hint">{share(c)}</span>
    {:else}
      <span class="faint">{none}</span>
    {/if}
  </div>
{/snippet}

<Dialog title="Improver" width={560} onclose={() => (ui.dialog = null)}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form class="form" id="improver" onsubmit={save} {onkeydown}>
    <label class="switch">
      <input type="checkbox" bind:checked={enabled} disabled={!known || !online || (!wasOn && others.length > 0)} />
      <span>On</span>
    </label>
    <span class="hint">
      {#if !online}
        {hostName} is offline.
      {:else if !known}
        Coocoo on {hostName} is too old for this; update it there.
      {:else if wasOn && !enabled}
        Its rounds end, and its current work and that of the agents it started is stopped. Its findings, posts and settings stay for the next time.
      {:else}
        An agent that watches your agents on {hostName} and the hosts linked to it, finds friction in measured numbers, gets small improvements made, measures
        again and reports briefly. Off, it costs nothing; on, every round uses your quota. Only you can switch it on or off.
      {/if}
    </span>

    <RoleReach {hostId} role="Improver" isOn={mine} {others} hosts={known?.hosts ?? []} end={(r) => fleet.endImprover(r)} />

    <fieldset class="modes" disabled={!enabled}>
      <legend>Independence</legend>
      {#each MODES as m (m.id)}
        <label class:on={mode === m.id}>
          <input type="radio" name="mode" value={m.id} bind:group={mode} />
          <span><b>{m.label}</b><span class="hint">{m.text}</span></span>
        </label>
      {/each}
      <span class="hint">Releases, restarts, deletions and anything that costs money need your okay either way.</span>
    </fieldset>

    <fieldset class="field times" disabled={!enabled}>
      <span>Rounds</span>
      <div class="list">
        {#each times as _, i (i)}
          <span class="time">
            <input class="input" type="time" bind:value={times[i]} aria-label="Round {i + 1}" required />
            {#if times.length > 1}
              <button class="btn ghost icon sm" type="button" title="Remove" aria-label="Remove round {i + 1}" onclick={() => times.splice(i, 1)}><X size={13} /></button>
            {/if}
          </span>
        {/each}
        {#if times.length < 6}<button class="btn sm" type="button" onclick={() => times.push('12:00')}><Plus size={13} /> Add</button>{/if}
      </div>
      <span class="hint">{zone} · skipped when nothing happened since the last one</span>
    </fieldset>

    <div class="row2">
      <div class="field">
        <span>Model</span>
        <ModelPicker {models} value={model} onselect={(v) => (model = v)} onopen={refreshModels} defaultLabel="Default" variant="field" />
        {#if modelsError}<span class="hint">{modelsError}</span>{/if}
      </div>
      <label class="field">
        <span>Thinking</span>
        <select class="select" bind:value={thinking} disabled={!enabled}>
          <option value="">Default</option>
          {#each THINKING as t (t)}<option value={t}>{t}</option>{/each}
          {#if seed.thinking && !THINKING.includes(seed.thinking)}<option value={seed.thinking}>{seed.thinking}</option>{/if}
        </select>
      </label>
    </div>

    {#if home}
      <div class="field">
        <span>Costs</span>
        {#if costs}
          <div class="costs">
            {@render amount(costs.round ? costs.round.endedAt || !wasOn ? `Last round, ${dateTime(costs.round.at)}` : 'This round, so far' : 'Last round', costs.lastRound, 'none in the last 30 days')}
            {@render amount('Last 30 days', costs.days30, '')}
          </div>
          <span class="hint">API equivalent: what the tokens would cost at API prices, a subscription is billed differently. What a project's coordinator uses for its orders counts there, not here.</span>
          {#if costs.missing?.length}<span class="hint warn">May be incomplete: {costs.missing.join('; ')}</span>{/if}
        {:else if costsError}
          <span class="hint err">{costsError}</span>
        {:else}
          <span class="hint">Adding up…</span>
        {/if}
      </div>

      <label class="field">
        <span>Your rules <span class="faint mono">{rules?.path ?? '.coocoo/coordinator.md'}</span></span>
        <textarea class="textarea mono rules" rows="6" bind:value={rulesText} disabled={!rules} spellcheck="false" placeholder={rules ? '- Write in German\n- Leave the project … alone' : 'Loading…'}
        ></textarea>
        {#if rulesError}<span class="hint err">{rulesError}</span>{/if}
        <span class="hint">They add to the built-in ones: measure before changing, two improvements at a time, five posts a day.</span>
      </label>
    {/if}
  </form>
  {#snippet footer()}
    {#if wasOn}
      <button class="btn left" type="button" disabled={running || busy} onclick={runNow}>
        {#if running}<span class="spinner"></span>{:else}<Play size={13} />{/if} Run round now
      </button>
    {/if}
    <button class="btn" type="button" onclick={() => (ui.dialog = null)}>Cancel</button>
    <button class="btn primary" type="submit" form="improver" disabled={busy || (!enabled && !wasOn)}>
      {#if busy}<span class="spinner"></span>{/if}
      {enabled === wasOn ? 'Save' : enabled ? 'Switch on' : 'Switch off'}
    </button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .form > .switch {
    align-self: flex-start;
    margin-bottom: -8px;
  }
  .row2,
  .costs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  fieldset:disabled {
    opacity: 0.6;
  }
  .modes {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  legend {
    padding: 0 0 5px;
    font-size: var(--fs-sm);
    font-weight: 500;
    color: var(--text-2);
  }
  .modes label {
    display: flex;
    gap: 10px;
    padding: 9px 12px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    cursor: pointer;
  }
  .modes label.on {
    border-color: var(--accent);
  }
  .modes input {
    flex: none;
    margin: 3px 0 0;
    accent-color: var(--accent);
  }
  .modes label > span {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .modes b {
    font-weight: 500;
  }
  .list {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .time {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .time .input {
    width: 112px;
  }
  .cost {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 9px 12px;
    border-radius: var(--r);
    background: var(--bg-2);
  }
  .cost b {
    font-size: var(--fs-lg);
    font-weight: 600;
  }
  .rules {
    min-height: 90px;
    font-size: 11.5px;
  }
  .err {
    color: var(--red);
  }
  .warn {
    color: var(--amber);
  }
  .left {
    margin-right: auto;
  }
  @media (max-width: 640px) {
    .row2 {
      grid-template-columns: 1fr;
    }
  }
</style>
