<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key, splitKey } from '../lib/fleet.svelte';
  import { cost } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import IntroDialog from '../components/IntroDialog.svelte';
  import ModelPicker from '../components/ModelPicker.svelte';
  import { browserZone } from '../components/ScheduleDialog.svelte';
  import IntroExample from './IntroExample.svelte';
  import { MEASURED } from './measured';

  // What a project coordinator is for, and the way to the one a project has, or switching one on where
  // there is none.

  /** The project it is about: the one with several agents. Opened by hand: none, the user picks. */
  let { hostId, projectId }: { hostId?: string; projectId?: string } = $props();

  const projects = $derived(
    Object.values(fleet.projects)
      .filter((p) => !p.persona && fleet.host(p.hostId)?.online && fleet.improvers[p.hostId]?.home?.projectId !== p.id)
      .sort((a, b) => a.name.localeCompare(b.name)),
  );
  const latest = untrack(() => fleet.agentList.find((a) => projects.some((p) => p.id === a.projectId && p.hostId === a.hostId)));

  /** Gone meanwhile: the user picks, as if they had opened it. */
  const given = untrack(() => projects.some((p) => p.id === projectId && p.hostId === hostId));

  let step = $state(0);
  let picked = $state(untrack(() => (given ? key(hostId!, projectId!) : latest ? key(latest.hostId, latest.projectId!) : '')));
  let time = $state('07:30');
  let model = $state('');
  let busy = $state(false);
  let error = $state('');

  const project = $derived(fleet.projects[picked]);
  const host = $derived(picked ? splitKey(picked)[0] : '');
  const has = $derived.by(() => {
    const c = project && fleet.coordinator(host, project.id);
    return c?.enabled ? c : undefined;
  });
  const several = $derived(new Set(projects.map((p) => p.hostId)).size > 1);

  const refreshModels = () => fleet.refreshModels(host).catch(() => {});
  const month = (perRound: number) => `$${Math.round(perRound * 30)}`;

  async function onnext() {
    if (step === 0) return void step++;
    if (!project) return ui.submitDialog();
    if (has) {
      ui.submitDialog();
      return router.go({ name: 'agent', host, id: has.agentId });
    }
    if (!/^\d{2}:\d{2}$/.test(time)) return void (error = 'Pick the time of the daily round.');
    busy = true;
    error = '';
    try {
      const c = await fleet.setCoordinator(host, { projectId: project.id, enabled: true, time, timezone: browserZone, model: model || undefined });
      ui.submitDialog();
      router.go({ name: 'agent', host, id: c.agentId });
    } catch (e) {
      error = `Could not switch it on: ${e instanceof Error ? e.message : String(e)}`;
    } finally {
      busy = false;
    }
  }
</script>

<IntroDialog
  title={step === 0 ? 'The project coordinator' : !project || has ? 'It is there already' : 'Switch it on?'}
  {step}
  steps={2}
  {busy}
  choice={step === 1 && !!project}
  next={step === 0 ? 'Next' : !project ? 'Done' : has ? 'Open its chat' : 'Switch on'}
  {onnext}
>
  {#if step === 0}
    <h3>Say what you want. It hands out the work and asks you only about real decisions.</h3>
    <IntroExample />
    <p>
      A coordinator is an agent that leads the others in one project: it picks one that fits or starts a new one, and tells you the result. Secrets and permissions always come to you, and
      Coocoo asks you before unmerged work is deleted.
    </p>
  {:else if !project}
    <p>Every project you add gets a coordinator. Add your first project, then tell its coordinator what should happen.</p>
  {:else}
    {#if !given && projects.length > 1}
      <label class="field">
        <span>Project</span>
        <select class="select" bind:value={picked} disabled={busy}>
          {#each projects as p (key(p.hostId, p.id))}<option value={key(p.hostId, p.id)}>{p.name}{several ? ` · ${fleet.host(p.hostId)?.name}` : ''}</option>{/each}
        </select>
      </label>
    {/if}
    {#if has}
      <h3>“{project.name}” has one. Tell it what should happen next.</h3>
      <p>You find it in the sidebar under <b>Coordinators</b>. At first it may ask which model to use for which kind of work; it keeps your answer as a rule.</p>
    {:else}
      <h3>“{project.name}” has no coordinator yet.</h3>
      <div class="row">
        <label class="field">
          <span>Daily round at</span>
          <input class="input" type="time" bind:value={time} disabled={busy} required />
        </label>
        <div class="field">
          <span>Model</span>
          <ModelPicker models={fleet.models[host] ?? []} value={model} onselect={(v) => (model = v)} onopen={refreshModels} defaultLabel="Default" variant="field" />
        </div>
      </div>
    {/if}
    <div class="costs">
      <p>
        <b>What it costs.</b>
        {has ? 'Your messages to it and its daily round use your quota.' : 'Off, nothing. On, your messages to it and its daily round use your quota.'}
        The round{has ? ` (${has.time})` : ''} looks at the project’s agents, tidies up and leaves you a report. It is skipped while nothing happens in the
        project.{has && !has.nextRoundAt ? ' The first one comes after the first message to it.' : ''}
      </p>
      <p>
        {MEASURED.rounds} rounds measured in {MEASURED.when} came to {cost(MEASURED.from)} to {cost(MEASURED.to)} each at API prices. With one every day that would be
        <b>{month(MEASURED.from)} to {month(MEASURED.to)} a month per project</b>; yours can be less or more. The agents it starts come on top.
      </p>
    </div>
    {#if has}
      <p>Don’t want it? <button class="link" type="button" onclick={() => (ui.dialog = { kind: 'coordinator', hostId: host, projectId: project.id })}>Switch it off or change it</button></p>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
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
  b {
    color: var(--text);
    font-weight: 500;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .costs {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 11px 13px;
    border-radius: var(--r);
    background: var(--bg-2);
  }
  .costs p {
    font-size: 13px;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font: inherit;
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .err {
    color: var(--red);
  }
</style>
