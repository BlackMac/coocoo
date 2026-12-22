<script lang="ts">
  import { untrack } from 'svelte';
  import { RpcError } from '../lib/client';
  import { fleet, key } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import Dialog from './Dialog.svelte';
  import FolderBrowser from './FolderBrowser.svelte';

  // Gives a project another folder on its host. Props are fixed for the dialog's lifetime.
  let { hostId, projectId }: { hostId: string; projectId: string } = $props();

  const project = $derived(fleet.project(hostId, projectId));
  const start = untrack(() => project?.path ?? '');
  const coordinator = $derived(fleet.coordinator(hostId, projectId));
  /** Agents in the project folder itself; they stay there. */
  const staying = $derived(
    fleet.agentsOf(hostId, projectId).filter((a) => a.status !== 'stopped' && !a.worktree && a.id !== coordinator?.agentId).length,
  );

  let path = $state(start);
  let browser = $state<FolderBrowser>();
  let busy = $state(false);
  /** Shown in the dialog: on a phone it covers the toasts. */
  let error = $state('');
  const wanted = $derived(path.trim());

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!wanted || wanted === project?.path || busy) return;
    busy = true;
    error = '';
    try {
      const r = await fleet.call('projects.setPath', { id: projectId, path: wanted }, hostId, 120_000);
      fleet.projects[key(hostId, projectId)] = r.project;
      ui.submitDialog();
      const moved = r.coordinatorMoved ? 'The coordinator continues there with your next message.' : '';
      if (r.rules === 'kept') {
        ui.toast(
          'info',
          'Folder changed: both folders have coordinator rules',
          `The ones in ${r.project.path} count now; those in the old folder were left as they are.`,
          { label: 'Show rules', run: () => (ui.dialog = { kind: 'coordinator', hostId, projectId }) },
        );
      } else {
        ui.toast('success', 'Folder changed', [moved, r.rules === 'copied' ? 'Its rules were copied.' : ''].filter(Boolean).join(' ') || r.project.path);
      }
    } catch (err) {
      const old = err instanceof RpcError && err.code === 'unknown_method';
      const host = fleet.host(hostId)?.name ?? 'This host';
      error = old ? `${host} runs an older Coocoo version. Update it to change a project's folder.` : err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog title="Change folder of {project?.name ?? 'project'}" width={560} onclose={() => (ui.dialog = null)}>
  <form id="project-folder" class="form" onsubmit={save}>
    <label class="field">
      <span>Folder <span class="faint">on {fleet.host(hostId)?.name ?? hostId}</span></span>
      <input
        class="input mono"
        bind:value={path}
        spellcheck="false"
        autocomplete="off"
        onkeydown={(e) => e.key === 'Tab' && !e.shiftKey && path && (e.preventDefault(), browser?.browse(path))}
      />
      {#if error}<span class="hint err" role="alert">Not changed: {error}</span>{/if}
    </label>
    <FolderBrowser bind:this={browser} host={hostId} {start} bind:path />
    <p class="hint">Click to select, double-click to open. No files are moved.</p>
    <ul class="hint">
      <li>Name, board, schedules, secrets and settings stay.</li>
      {#if coordinator}
        <li>The coordinator continues in the new folder and keeps its chat. Its rules are copied unless the new folder has some.</li>
      {/if}
      {#if staying}
        <li>{staying === 1 ? 'One other agent stays' : `${staying} other agents stay`} in <code>{project?.path}</code>.</li>
      {/if}
    </ul>
  </form>
  {#snippet footer()}
    <button class="btn" onclick={() => (ui.dialog = null)}>Cancel</button>
    <button class="btn primary" type="submit" form="project-folder" disabled={!wanted || wanted === project?.path || busy}>
      {#if busy}<span class="spinner"></span>{/if}Change folder
    </button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .hint {
    margin: 0;
  }
  .err {
    color: var(--red);
    overflow-wrap: anywhere;
  }
  ul.hint {
    padding-left: 18px;
  }
  .hint code {
    overflow-wrap: anywhere;
  }
</style>
