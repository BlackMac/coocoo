<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import type { CoordinatorRules, ModelInfo, ParamsOf } from '../lib/protocol';
  import Dialog from './Dialog.svelte';
  import FleetSection from './FleetSection.svelte';
  import ModelPicker from './ModelPicker.svelte';
  import { browserZone } from './ScheduleDialog.svelte';
  import { Play } from '../lib/icons';

  // Sets up or changes a project's coordinator and edits its rules file. Props are fixed for the
  // dialog's lifetime.
  let { hostId, projectId }: { hostId: string; projectId: string } = $props();

  const THINKING = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'];

  const existing = untrack(() => fleet.coordinator(hostId, projectId));
  const agent = untrack(() => (existing ? fleet.agent(hostId, existing.agentId) : undefined));
  const wasOn = !!existing?.enabled;
  const seed = { time: existing?.time ?? '07:30', maxAgents: existing?.maxAgents ?? 3, model: agent?.model ?? '', thinking: agent?.thinking ?? '' };

  // Opened from "Set up…" while off: on is what the user came for.
  let enabled = $state(true);
  const wasFleet = untrack(() => !!agent?.fleet);
  let isFleet = $state(wasFleet);
  let time = $state(seed.time);
  let maxAgents = $state(seed.maxAgents);
  let model = $state(seed.model);
  let thinking = $state(seed.thinking);
  let busy = $state(false);
  let running = $state(false);
  const models = $derived<ModelInfo[]>(fleet.models[hostId] ?? []);
  let modelsError = $state('');
  let rules = $state<CoordinatorRules | null>(null);
  let rulesText = $state('');
  let rulesError = $state('');

  const zone = existing?.timezone ?? browserZone;
  /** Set up with its project: no round before its first message. */
  const unused = wasOn && !existing?.nextRoundAt;

  /** Shows the cached list at once and replaces it when the fresh one arrives. */
  function refreshModels() {
    fleet.refreshModels(hostId).then(
      () => (modelsError = ''),
      (e) => {
        if (!fleet.models[hostId]) modelsError = e instanceof Error ? e.message : String(e);
      },
    );
  }
  $effect(refreshModels);

  $effect(() => {
    fleet.coordinatorRules(hostId, projectId).then(
      (r) => {
        rules = r;
        rulesText = r.text;
      },
      (err) => (rulesError = err instanceof Error ? err.message : String(err)),
    );
  });

  /** What `coordinators.set` gets: everything chosen when switching it on, else only what changed. */
  function changes(): ParamsOf<'coordinators.set'> | undefined {
    if (enabled && !wasOn) {
      return { projectId, enabled: true, time, timezone: existing ? undefined : zone, maxAgents, model: model || undefined, thinking: thinking || undefined };
    }
    if (!existing) return undefined;
    const p: ParamsOf<'coordinators.set'> = { projectId };
    if (enabled !== wasOn) p.enabled = enabled;
    if (time !== seed.time) p.time = time;
    if (maxAgents !== seed.maxAgents) p.maxAgents = maxAgents;
    if (model !== seed.model) p.model = model;
    if (thinking !== seed.thinking) p.thinking = thinking;
    return Object.keys(p).length > 1 ? p : undefined;
  }

  async function save(e?: SubmitEvent) {
    e?.preventDefault();
    if (busy) return;
    if (!/^\d{2}:\d{2}$/.test(time)) return ui.toast('error', 'Pick the time of the daily round');
    if (!Number.isInteger(maxAgents) || maxAgents < 1 || maxAgents > 10) return ui.toast('error', 'Agents at once must be between 1 and 10');
    busy = true;
    try {
      const params = changes();
      if (params) await fleet.setCoordinator(hostId, params);
      if (rules && rulesText !== rules.text) rules = await fleet.saveCoordinatorRules(hostId, projectId, rulesText);
      // Last: granting it may move the round, and is refused while another one has the role.
      const fleetOn = isFleet && enabled;
      if (fleetOn !== wasFleet && (enabled || !wasOn)) await fleet.setFleetRole(hostId, projectId, fleetOn);
      ui.submitDialog();
    } catch (err) {
      ui.error('Could not save the coordinator', err);
    } finally {
      busy = false;
    }
  }

  async function runNow() {
    running = true;
    try {
      await fleet.runCoordinator(hostId, projectId);
      ui.toast('success', 'Round started');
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

<Dialog title="Coordinator" width={560} onclose={() => (ui.dialog = null)}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form class="form" id="coordinator" onsubmit={save} {onkeydown}>
    <label class="switch">
      <input type="checkbox" bind:checked={enabled} />
      <span>On for this project</span>
    </label>

    <FleetSection {hostId} {projectId} available={enabled} bind:on={isFleet} />

    <div class="row2">
      <label class="field">
        <span>Daily round</span>
        <input class="input" type="time" bind:value={time} required />
        <span class="hint">{zone} · {unused ? 'the first one comes after your first message' : 'skipped when nothing changed since the last round'}</span>
      </label>
      <label class="field">
        <span>Agents at once</span>
        <input class="input num" type="number" min="1" max="10" step="1" bind:value={maxAgents} required />
        <span class="hint">It starts no more than this many working agents.</span>
      </label>
    </div>

    <div class="row2">
      <div class="field">
        <span>Coordinator's model</span>
        <ModelPicker {models} value={model} onselect={(v) => (model = v)} onopen={refreshModels} defaultLabel="Default" variant="field" />
        {#if modelsError}<span class="hint">{modelsError}</span>{/if}
      </div>
      <label class="field">
        <span>Thinking</span>
        <select class="select" bind:value={thinking}>
          <option value="">Default</option>
          {#each THINKING as t (t)}<option value={t}>{t}</option>{/each}
          {#if seed.thinking && !THINKING.includes(seed.thinking)}<option value={seed.thinking}>{seed.thinking}</option>{/if}
        </select>
      </label>
    </div>

    <label class="field">
      <span>Rules <span class="faint mono">{rules?.path ?? '.coocoo/coordinator.md'}</span></span>
      <textarea
        class="textarea mono rules"
        rows="9"
        bind:value={rulesText}
        disabled={!rules}
        spellcheck="false"
        placeholder={rules ? '## Models\n- Small fixes, tests, docs: …' : rulesError ? '' : 'Loading…'}
      ></textarea>
      {#if rulesError}<span class="hint err">{rulesError}</span>{/if}
      <span class="hint">The coordinator writes a rule after it asked you once; you can edit the file here or in the repository.</span>
    </label>
  </form>
  {#snippet footer()}
    {#if wasOn}
      <button class="btn run" type="button" disabled={running || busy} onclick={runNow}>
        {#if running}<span class="spinner"></span>{:else}<Play size={13} />{/if} Run round now
      </button>
    {:else}
      <span class="hint grow">⌘↵ to save</span>
    {/if}
    <button class="btn" type="button" onclick={() => (ui.dialog = null)}>Cancel</button>
    <button class="btn primary" type="submit" form="coordinator" disabled={busy}>
      {#if busy}<span class="spinner"></span>{/if}
      Save
    </button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .row2 {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .rules {
    min-height: 140px;
    font-size: 11.5px;
  }
  .err {
    color: var(--red);
  }
  .run,
  .grow {
    margin-right: auto;
  }
  .grow {
    align-self: center;
  }
  @media (max-width: 640px) {
    .row2 {
      grid-template-columns: 1fr;
    }
  }
</style>
