<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import ModelPicker from './ModelPicker.svelte';
  import { router } from '../lib/router.svelte';
  import { ui, type Draft } from '../lib/ui.svelte';
  import type { ModelInfo } from '../lib/protocol';
  import { attach } from '../lib/attach';
  import { fileDrop } from '../lib/drop';
  import { bytes } from '../lib/format';
  import { pasted, pickedFiles } from '../lib/upload';
  import Dialog from './Dialog.svelte';
  import DropHint from './DropHint.svelte';
  import FileChip from './FileChip.svelte';
  import ImageThumbs from './ImageThumbs.svelte';
  import { GitBranch } from '../lib/icons';

  let { hostId, projectId }: { hostId?: string; projectId?: string } = $props();

  const CUSTOM = '__cwd__';
  const THINKING = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'];

  const onlineProjects = $derived(fleet.projectList.filter((p) => fleet.host(p.hostId)?.online));
  // Dialog props are fixed for its lifetime; they only seed the form.
  const initial = untrack(() => {
    if (projectId && hostId) return `${hostId}:${projectId}`;
    const first = fleet.projectList.find((p) => (!hostId || p.hostId === hostId) && fleet.host(p.hostId)?.online);
    return first ? `${first.hostId}:${first.id}` : CUSTOM;
  });

  let target = $state(initial);
  let customHost = $state(untrack(() => hostId ?? fleet.homeId));
  let cwd = $state('');
  let title = $state('');
  /** The first message. */
  let draft = $state<Draft>({ text: '', images: [], elements: [], files: [] });
  let dragOver = $state(false);
  let worktree = $state(false);
  let branch = $state('');
  let base = $state('');
  let model = $state('');
  let thinking = $state('');
  let busy = $state(false);
  let modelsError = $state('');

  const project = $derived(target === CUSTOM ? undefined : fleet.projects[target]);
  const host = $derived(project?.hostId ?? customHost);
  const isGit = $derived(!!project?.git);

  const models = $derived<ModelInfo[]>(fleet.models[host] ?? []);
  /** Shows the cached list at once and replaces it when the fresh one arrives. */
  function refreshModels(h = host) {
    fleet.refreshModels(h).then(
      () => {
        if (h === host) modelsError = '';
      },
      (e) => {
        if (h === host && !fleet.models[h]) modelsError = e instanceof Error ? e.message : String(e);
      },
    );
  }
  $effect(() => {
    modelsError = '';
    refreshModels(host);
  });

  const onpaste = (e: ClipboardEvent) => {
    const files = pasted(e);
    if (files) void attach(draft, files);
  };
  const thumbs = $derived(draft.images.map((im) => ({ key: String(im.id), name: im.name, src: `data:${im.image.mimeType};base64,${im.image.data}` })));

  async function create(e?: SubmitEvent) {
    e?.preventDefault();
    if (busy) return;
    if (!project && !cwd.trim()) return ui.toast('error', 'Pick a project or enter a directory');
    busy = true;
    const text = draft.text.trim();
    const images = $state.snapshot(draft.images);
    // Files need an agent to go to: its chat uploads them, then sends the message.
    const later = draft.files.length > 0;
    try {
      const wt = worktree && isGit ? (branch.trim() || base.trim() ? { branch: branch.trim() || undefined, base: base.trim() || undefined } : true) : undefined;
      const a = await fleet.call(
        'agents.create',
        {
          projectId: project?.id,
          cwd: project ? undefined : cwd.trim(),
          title: title.trim() || undefined,
          prompt: (!later && text) || undefined,
          task: (later && text) || undefined,
          images: !later && images.length ? images.map((i) => i.image) : undefined,
          worktree: wt,
          model: model || undefined,
          thinking: thinking || undefined,
        },
        host,
        60_000,
      );
      fleet.agents[`${a.hostId}:${a.id}`] = a;
      if (later) {
        const k = key(a.hostId, a.id);
        ui.drafts[k] = draft;
        ui.sendDraft = k;
      }
      // Shown at once while omp starts; its `user` item replaces it.
      else if (text || images.length) fleet.noteSent(a.hostId, a.id, text, images);
      ui.submitDialog();
      router.go({ name: 'agent', host: a.hostId, id: a.id });
    } catch (err) {
      ui.error('Could not create agent', err);
    } finally {
      busy = false;
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void create();
    }
  }
</script>

<Dialog
  title="New agent"
  width={560}
  onclose={() => (ui.dialog = null)}
  drop={fileDrop({ over: (at) => (dragOver = !!at), drop: (files) => void attach(draft, files) })}
>
  <form class="form" id="new-agent" onsubmit={create}>
    <div class="row2">
      <label class="field">
        <span>Project</span>
        <select class="select" bind:value={target}>
          {#each fleet.hostList.filter((h) => h.online) as h (h.id)}
            {@const ps = onlineProjects.filter((p) => p.hostId === h.id)}
            {#if ps.length}
              <optgroup label={h.name}>
                {#each ps as p (p.id)}<option value="{p.hostId}:{p.id}">{p.name}</option>{/each}
              </optgroup>
            {/if}
          {/each}
          <option value={CUSTOM}>Other directory…</option>
        </select>
      </label>
      <label class="field">
        <span>Host</span>
        {#if project}
          <input class="input" value={fleet.host(project.hostId)?.name ?? project.hostId} disabled />
        {:else}
          <select class="select" bind:value={customHost}>
            {#each fleet.hostList.filter((h) => h.online) as h (h.id)}<option value={h.id}>{h.name}</option>{/each}
          </select>
        {/if}
      </label>
    </div>
    {#if !project}
      <label class="field">
        <span>Working directory</span>
        <input class="input mono" bind:value={cwd} placeholder="/home/me/src/repo" spellcheck="false" />
      </label>
    {/if}
    <div class="field">
      <label class="field">
        <span>Task</span>
        <!-- svelte-ignore a11y_autofocus -->
        <textarea class="textarea" rows="5" bind:value={draft.text} {onkeydown} {onpaste} placeholder="What should the agent do? (optional — you can prompt later)" autofocus></textarea>
      </label>
      {#if draft.files.length}
        <div class="files">
          {#each draft.files as f (f.id)}
            <FileChip name={f.name} size={bytes(f.size)} count={f.folder ? f.entries.length : undefined} disabled={busy} onremove={() => (draft.files = draft.files.filter((x) => x.id !== f.id))} />
          {/each}
        </div>
      {/if}
      <ImageThumbs images={thumbs} onpick={(files) => void attach(draft, pickedFiles(files))} onremove={(key) => (draft.images = draft.images.filter((im) => String(im.id) !== key))} />
    </div>
    <label class="field">
      <span>Title <span class="faint">(optional)</span></span>
      <input class="input" bind:value={title} placeholder="Derived from the task when empty" />
    </label>

    <div class="wt" class:disabled={!isGit}>
      <label class="switch">
        <input type="checkbox" bind:checked={worktree} disabled={!isGit} />
        <span><GitBranch size={13} /> Run in a new git worktree</span>
      </label>
      {#if !isGit && project}<span class="hint">Not a git repository</span>{/if}
      {#if worktree && isGit}
        <div class="row2">
          <label class="field">
            <span>Branch</span>
            <input class="input mono" bind:value={branch} placeholder="Named from the task when empty" spellcheck="false" />
          </label>
          <label class="field">
            <span>Base</span>
            <input class="input mono" bind:value={base} placeholder={project?.git?.branch ?? 'HEAD'} spellcheck="false" />
          </label>
        </div>
      {/if}
    </div>

    <div class="row2">
      <div class="field">
        <span>Model</span>
        <ModelPicker {models} value={model} onselect={(v) => (model = v)} onopen={() => refreshModels()} defaultLabel="Default" variant="field" />
        {#if modelsError}<span class="hint">{modelsError}</span>{/if}
      </div>
      <label class="field">
        <span>Thinking</span>
        <select class="select" bind:value={thinking}>
          <option value="">Default</option>
          {#each THINKING as t (t)}<option value={t}>{t}</option>{/each}
        </select>
      </label>
    </div>
    {#if dragOver}<DropHint>Drop files to attach</DropHint>{/if}
  </form>
  {#snippet footer()}
    <span class="hint grow">⌘↵ to create</span>
    <button class="btn" type="button" onclick={() => (ui.dialog = null)}>Cancel</button>
    <button class="btn primary" type="submit" form="new-agent" disabled={busy}>
      {#if busy}<span class="spinner"></span>{/if} Create agent
    </button>
  {/snippet}
</Dialog>

<style>
  .form {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .files {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .row2 {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .wt {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
  }
  .wt.disabled {
    opacity: 0.7;
  }
  .switch span {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .grow {
    margin-right: auto;
    align-self: center;
  }
  textarea {
    min-height: 96px;
  }
  @media (max-width: 640px) {
    .row2 {
      grid-template-columns: 1fr;
    }
  }
</style>
