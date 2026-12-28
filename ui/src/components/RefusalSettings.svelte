<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import type { HostInfo, RefusalChoice, RefusalSettings } from '../lib/protocol';
  import { providerOf } from '../lib/refusal';
  import { ui } from '../lib/ui.svelte';
  import { X } from '../lib/icons';
  import HostDot from './HostDot.svelte';

  // What happens on a host after a refusal, and in its projects that differ from it.
  let { host: h }: { host: HostInfo } = $props();

  /** `null`: an older host. */
  let settings = $state<RefusalSettings | null>();
  $effect(() => {
    const id = h.id;
    untrack(() => {
      fleet
        .call('refusals.settings', undefined, id, 60_000)
        .then((s) => (settings = s))
        .catch((err) => {
          if ((err as { code?: string }).code === 'unknown_method') settings = null;
          else ui.error('Could not load what happens after a refusal', err);
        });
      fleet.refreshModels(id).catch(() => {});
    });
  });

  const models = $derived(fleet.models[h.id] ?? []);
  const projects = $derived(
    Object.values(fleet.projects)
      .filter((p) => p.hostId === h.id)
      .sort((a, b) => a.name.localeCompare(b.name)),
  );
  const own = $derived(projects.filter((p) => settings?.projects[p.id]));
  const others = $derived(projects.filter((p) => !settings?.projects[p.id]));

  /** Shows the choice in force again when the user takes a new one back. */
  let shown = $state(0);

  function save(params: { projectId?: string; choice?: RefusalChoice; inherit?: boolean }) {
    fleet
      .call('refusals.settings', params, h.id, 60_000)
      .then((s) => (settings = s))
      .catch((err) => ui.error('Could not change what happens after a refusal', err))
      .finally(() => shown++);
  }

  function choose(projectId: string | undefined, choice: RefusalChoice) {
    if (!choice.auto) return save({ projectId, choice });
    const where = projectId ? `in ${fleet.project(h.id, projectId)?.name ?? 'this project'}` : `on ${h.name}`;
    const data = choice.model
      ? `The whole chat, with everything the agent read and wrote in it, then goes to the provider of ${choice.model}: ${providerOf(choice.model)}.`
      : 'It is an older model of the same provider, so the chat stays there.';
    shown++;
    ui.dialog = {
      kind: 'confirm',
      title: 'Go on with another model by itself?',
      message: `After a refusal ${where}, agents go on with another model without asking you. ${data} Its answers can be worse, and it has rules and costs of its own. The chat says when that happens. The agent is back on its own model with its next fresh context.`,
      action: 'Switch on',
      run: () => save({ projectId, choice }),
    };
  }
</script>

{#snippet row(choice: RefusalChoice, projectId?: string)}
  {#key shown}
    <span class="picks">
      <select class="select" aria-label="After a refusal" value={choice.auto ? 'auto' : 'ask'} onchange={(e) => choose(projectId, { ...choice, auto: e.currentTarget.value === 'auto' })}>
        <option value="ask">I decide, offer me</option>
        <option value="auto">Go on by itself with</option>
      </select>
      <select class="select model" aria-label="Model" value={choice.model ?? ''} onchange={(e) => choose(projectId, { ...choice, model: e.currentTarget.value || undefined })}>
        <option value="">Another one of the same provider</option>
        {#if choice.model && !models.some((m) => `${m.provider}/${m.id}` === choice.model)}<option value={choice.model}>{choice.model}</option>{/if}
        {#each models as m (`${m.provider}/${m.id}`)}<option value="{m.provider}/{m.id}">{m.provider}: {m.name ?? m.id}</option>{/each}
      </select>
    </span>
  {/key}
{/snippet}

<div class="host">
  <div class="r">
    <span class="name"><HostDot online={h.online} />{h.name}</span>
    {#if settings === null}
      <span class="faint">Needs a newer Coocoo there</span>
    {:else if settings}
      {@render row(settings.host)}
    {:else}
      <span class="faint">Loading…</span>
    {/if}
  </div>
  {#if settings}
    {#each own as p (p.id)}
      <div class="r project">
        <span class="name ellipsis">{p.name}<button class="btn ghost icon sm" title="As on {h.name}" aria-label="{p.name}: as on {h.name}" onclick={() => save({ projectId: p.id, inherit: true })}><X size={13} /></button></span>
        {@render row(settings.projects[p.id], p.id)}
      </div>
    {/each}
    {#if others.length}
      <select class="select add" aria-label="A project that differs" value="" onchange={(e) => e.currentTarget.value && save({ projectId: e.currentTarget.value, choice: { ...settings!.host, auto: false } })}>
        <option value="">Differently in a project…</option>
        {#each others as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      </select>
    {/if}
  {/if}
</div>

<style>
  .host {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .r {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 16px;
  }
  .project {
    padding-left: 16px;
  }
  .name {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .picks {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    min-width: 0;
  }
  .select {
    width: auto;
    max-width: 100%;
    height: 28px;
  }
  .model {
    max-width: 280px;
  }
  .add {
    align-self: flex-start;
    color: var(--text-3);
  }
</style>
