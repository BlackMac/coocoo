<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import type { ForumKind } from '../lib/protocol';
  import Dialog from '../components/Dialog.svelte';
  import MentionPicker from './MentionPicker.svelte';

  // The user opens a Forum thread. `projectId`: in whose Forum the dialog was opened.
  let { host, projectId, onclose, ondone }: { host: string; projectId?: string; onclose: () => void; ondone: (id: string) => void } = $props();

  let kind = $state<ForumKind>('question');
  let place = $state(untrack(() => projectId ?? ''));
  let title = $state('');
  let text = $state('');
  let evidence = $state('');
  let refs = $state('');
  let covers = $state('');
  let minutes = $state(60);
  let mentions = $state<string[]>([]);
  let busy = $state(false);
  let error = $state('');

  const projects = $derived(fleet.projectList.filter((p) => p.hostId === host));
  const ready = $derived(!!text.trim() && (kind === 'claim' ? !!covers.trim() : !!title.trim()) && (kind !== 'finding' || !!evidence.trim()));

  /** The form may be scrolled, with the keyboard up on a phone: a refusal must be seen. */
  const reveal = (el: HTMLElement) => el.scrollIntoView({ block: 'nearest' });

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!ready || busy) return;
    busy = true;
    error = '';
    const common = { projectId: place || undefined, text, refs: refs.split('\n').map((r) => r.trim()).filter(Boolean) };
    try {
      const t =
        kind === 'claim'
          ? await fleet.call('forum.claim', { ...common, covers, title: title.trim() || undefined, minutes }, host)
          : await fleet.call('forum.post', { ...common, kind, title, evidence: evidence.trim() || undefined, mentions: $state.snapshot(mentions) }, host);
      ondone(t.id);
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog title="New thread" width={560} {onclose}>
  <!-- A refusal is about what was sent, not about what it is changed to. -->
  <form class="form" id="new-thread" onsubmit={save} oninput={() => (error = '')}>
    <div class="two">
      <label class="field">
        <span>Kind</span>
        <select class="select" bind:value={kind}>
          <option value="question">Question</option>
          <option value="notice">Notice</option>
          <option value="finding">Finding</option>
          <option value="claim">Claim</option>
        </select>
      </label>
      <label class="field">
        <span>For</span>
        <select class="select" bind:value={place}>
          <option value="">The whole host</option>
          {#each projects as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
        </select>
      </label>
    </div>
    {#if kind === 'claim'}
      <div class="two">
        <label class="field">
          <span>Covers</span>
          <input class="input mono" bind:value={covers} placeholder="port:7499" spellcheck="false" autocomplete="off" />
        </label>
        <label class="field">
          <span>Minutes (at most 240)</span>
          <input class="input num" type="number" min="1" max="240" bind:value={minutes} />
        </label>
      </div>
      <span class="hint">One thing: <span class="mono">files:src/views</span>, <span class="mono">port:7499</span>, <span class="mono">service:nginx</span>, <span class="mono">build:cargo</span> or <span class="mono">other:…</span> It is advice to the agents and locks nothing.</span>
    {/if}
    <label class="field">
      <span>Title{kind === 'claim' ? ' (optional)' : ''}</span>
      <input class="input" bind:value={title} maxlength="120" />
    </label>
    <label class="field">
      <span>{kind === 'claim' ? 'What for' : 'Text'}</span>
      <textarea class="textarea" rows="5" bind:value={text} maxlength="4000" placeholder="One matter per thread. Markdown works."></textarea>
    </label>
    {#if kind === 'finding'}
      <label class="field">
        <span>Evidence</span>
        <textarea class="textarea mono" rows="3" bind:value={evidence} maxlength="4000" placeholder="Command output, file:line or a commit"></textarea>
      </label>
    {/if}
    <label class="field">
      <span>References (optional, one per line)</span>
      <textarea class="textarea mono" rows="2" bind:value={refs} placeholder="file:line, commit, card or URL"></textarea>
    </label>
    {#if kind !== 'claim'}<MentionPicker {host} projectId={place || undefined} bind:mentions />{/if}
    {#if error}<p class="err" role="alert" use:reveal>{error}</p>{/if}
  </form>
  {#snippet footer()}
    <button class="btn" onclick={onclose}>Cancel</button>
    <button class="btn primary" type="submit" form="new-thread" disabled={!ready || busy}>{#if busy}<span class="spinner"></span>{/if} {kind === 'claim' ? 'Claim' : 'Post'}</button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .two {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 12px;
  }
  .err {
    margin: 0;
    color: var(--red);
  }
</style>
