<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { fleet, key, type Outgoing } from '../lib/fleet.svelte';
  import { ui, type Draft, type FileChip as Chip } from '../lib/ui.svelte';
  import { track } from '../lib/track';
  import type { AgentDetail, AgentSummary, ImageInput, ModelInfo, PromptContext } from '../lib/protocol';
  import { now } from '../lib/clock.svelte';
  import { ArrowUp, MousePointerClick, Paperclip, Square, X } from '../lib/icons';
  import { slashMenu } from '../lib/slash';
  import UsageMeter from './UsageMeter.svelte';
  import { attach } from '../lib/attach';
  import { attachedNote } from '../lib/attached';
  import { ago, bytes, compact } from '../lib/format';
  import { pasted, pickedFiles, uploadFile, type Picked } from '../lib/upload';
  import FileChip from '../components/FileChip.svelte';
  import ModelPicker from '../components/ModelPicker.svelte';
  import SlashMenu from './SlashMenu.svelte';

  let { agent: a, detail }: { agent: AgentSummary; detail?: AgentDetail } = $props();

  const THINKING = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh'];

  const k = $derived(key(a.hostId, a.id));
  // The view is keyed per agent, so the draft is fixed for this component's lifetime.
  const draft: Draft = untrack(() => ui.draft(key(a.hostId, a.id)));
  const running = $derived(a.status === 'running' || a.status === 'starting' || a.status === 'waiting');
  const readonly = $derived(a.status === 'stopped');
  /** The agent's queue; live-steered entries already reached the model and cannot be removed. */
  const queued = $derived([
    ...(detail?.queuedSteering ?? []).map((t, i) => ({ t, kind: 'Steer', queue: 'steering' as const, removable: i >= (detail?.queuedLiveSteered ?? 0) })),
    ...(detail?.queuedFollowUp ?? []).map((t) => ({ t, kind: 'Queued', queue: 'followUp' as const, removable: true })),
  ]);
  /** Queue entries being removed (`queue:text`). */
  let removing = $state<Record<string, boolean>>({});
  /** Mid-turn prompts sent from here that the agent's queue does not show yet. */
  const outgoing = $derived((fleet.outbox[k] ?? []).filter((e) => e.target === 'queue'));

  // ─── Fresh context: between turns, once the session's context is large, the next message can
  // start a new task in a fresh session (the daemon sets `freshAfter` from its thresholds) ──────
  /** The user's choice for the next message; unset follows the suggestion. */
  let contextPick = $state<PromptContext | null>(null);
  const offerFresh = $derived(!running && !readonly && (a.freshAfter != null || !!a.refused) && !!a.sessionFile);
  /** Idle long enough that the provider's cache of the old context is gone. */
  const suggestFresh = $derived(offerFresh && a.freshAfter != null && now.value >= (a.freshAfter ?? Infinity));
  const context = $derived<PromptContext>((contextPick ?? (suggestFresh ? 'fresh' : 'keep')) === 'fresh' ? 'fresh' : 'keep');

  let mode = $state<'steer' | 'followUp'>('steer');
  const models = $derived<ModelInfo[]>(fleet.models[a.hostId] ?? []);
  let ta = $state<HTMLTextAreaElement>();
  let fileInput = $state<HTMLInputElement>();
  let picker = $state<ModelPicker>();

  // An error block asked for another model.
  $effect(() => {
    if (ui.modelPicker !== k || !picker) return;
    ui.modelPicker = null;
    void picker.show();
  });

  let modelsError = $state('');
  /** Shows the cached list at once and replaces it when the fresh one arrives. */
  function refreshModels(host = a.hostId) {
    fleet.refreshModels(host).then(
      () => (modelsError = ''),
      (e) => {
        if (!fleet.models[host]) modelsError = e instanceof Error ? e.message : String(e);
      },
    );
  }
  $effect(() => {
    modelsError = '';
    refreshModels(a.hostId);
  });

  // ─── Slash commands: omp's catalog for this agent, loaded when the first `/` is typed ──────
  const commands = $derived(fleet.commands[k]);
  let commandsLoading = $state(false);
  /** Draft text the menu was dismissed (Esc) for; it reopens once the text changes. */
  let dismissedFor = $state<string | null>(null);
  let slashActive = $state(0);
  const typingSlash = $derived(draft.text.startsWith('/') && !draft.text.includes('\n'));
  const menu = $derived(typingSlash && dismissedFor !== draft.text ? slashMenu(draft.text, commands ?? []) : undefined);
  const menuOpen = $derived(!!menu && (menu.options.length > 0 || commandsLoading || menu.stage === 'command'));

  $effect(() => {
    if (!typingSlash || commands || commandsLoading) return;
    commandsLoading = true;
    fleet
      .loadCommands(a.hostId, a.id)
      .catch((err) => ui.error('Could not load slash commands', err))
      .finally(() => (commandsLoading = false));
  });
  // A new query starts at the best match.
  $effect(() => {
    void draft.text;
    slashActive = 0;
  });

  function pick(index: number) {
    const option = menu?.options[index];
    if (!option) return;
    // Command names come from omp's catalog, so they carry no user text; arguments are never recorded.
    if (menu?.stage === 'command') track('slash', { agentId: a.id, projectId: a.projectId ?? undefined, meta: { command: option.label.slice(1) } });
    draft.text = option.insert;
    ta?.focus();
  }

  // Auto-grow the textarea up to ~40% of the viewport.
  $effect(() => {
    void draft.text;
    const box = ta?.parentElement;
    if (!ta || !box) return;
    // The box keeps its height while the text is measured, or the chat above would grow and scroll.
    box.style.height = `${box.offsetHeight}px`;
    ta.style.height = 'auto';
    ta.style.height = `${Math.min(ta.scrollHeight, window.innerHeight * 0.4)}px`;
    box.style.height = '';
  });

  // Focus the composer when the agent opens (desktop only: avoid popping the phone keyboard).
  $effect(() => {
    if (ta && matchMedia('(pointer: fine)').matches) ta.focus({ preventScroll: true });
  });

  function buildMessage(): { message: string; images: ImageInput[] } {
    const parts = [draft.text.trim()];
    const images: ImageInput[] = draft.images.map((i) => i.image);
    for (const el of draft.elements) {
      const r = el.inspect;
      const styles = Object.entries(r.styles)
        .map(([p, v]) => `  ${p}: ${v};`)
        .join('\n');
      parts.push(
        [
          `<selected-element url="${el.url}" selector="${r.selector}">`,
          `Box: ${Math.round(r.box.x)},${Math.round(r.box.y)} ${Math.round(r.box.width)}×${Math.round(r.box.height)}`,
          r.text ? `Text: ${r.text}` : '',
          `Computed styles:\n${styles}`,
          `HTML:\n${r.html}`,
          '</selected-element>',
        ]
          .filter(Boolean)
          .join('\n'),
      );
      if (r.screenshot) images.push({ mimeType: 'image/png', data: r.screenshot });
    }
    return { message: parts.filter(Boolean).join('\n\n'), images };
  }

  const canSend = $derived(!readonly && !draft.upload && (!!draft.text.trim() || draft.images.length > 0 || draft.elements.length > 0 || draft.files.length > 0));

  /**
   * Uploads the attached files to the agent's directory on its host (`agents.attachmentPath`, then
   * `fs.upload`). `false` when it failed or was cancelled: the draft stays, and sending it again
   * goes on with the files that are missing.
   */
  async function uploadAttachments(host: string, id: string, chips: Chip[]): Promise<boolean> {
    if (!chips.length) return true;
    draft.upload = { sent: 0, total: chips.reduce((n, f) => n + f.size, 0), cancelled: false };
    const up = draft.upload;
    try {
      let before = 0;
      for (const f of chips) {
        if (!f.path) {
          const at = await fleet.call('agents.attachmentPath', { id, name: f.name, folder: f.folder || undefined }, host);
          if (f.folder && !at.folder) throw new Error('The Coocoo on that computer is too old to take folders. Update it, or attach an archive (ZIP).');
          f.path = at.path;
        }
        // The path is new and reserved for this.
        const where = f.folder ? { root: f.path, overwrite: true } : { overwrite: true };
        for (const [i, e] of f.entries.entries()) {
          if (i >= f.done) {
            const path = f.folder ? `${f.path}/${e.path}` : f.path;
            if (!(await uploadFile(host, path, e.file, { ...where, progress: (n) => (up.sent = before + n), cancelled: () => up.cancelled }))) return false;
            f.done = i + 1;
          }
          before += e.file.size;
          up.sent = before;
        }
      }
      return true;
    } catch (err) {
      ui.error('Not sent: the files could not be uploaded', err);
      return false;
    } finally {
      draft.upload = undefined;
    }
  }

  /** Hands the prompt to the fleet outbox (shown at once, confirmed later) and clears the draft. */
  async function send(as?: 'auto') {
    if (!canSend) return;
    // Files added meanwhile wait for the next message. The user may be elsewhere by the end.
    const { hostId, id, projectId } = a;
    const chips = draft.files.slice();
    if (!(await uploadAttachments(hostId, id, chips))) return;
    const attached = attachedNote(chips.map((f) => ({ path: f.path!, name: f.name, size: bytes(f.size), count: f.folder ? f.entries.length : undefined })));
    const built = buildMessage();
    const message = [built.message, attached].filter(Boolean).join('\n\n');
    // Edit restores the text with the paths: the files are on the host already.
    const restore = {
      text: [draft.text.trim(), attached].filter(Boolean).join('\n\n'),
      images: $state.snapshot(draft.images),
      elements: $state.snapshot(draft.elements),
      files: [],
    };
    // A slash command never starts a task.
    const choice = offerFresh && !message.startsWith('/') ? context : undefined;
    if (choice) track('context', { agentId: id, projectId: projectId ?? undefined, meta: { pick: choice, suggested: suggestFresh ? 'fresh' : 'keep' } });
    fleet.sendPrompt(hostId, id, { message, images: built.images, draft: restore, context: choice }, as ?? (running ? mode : 'auto'));
    contextPick = null;
    draft.text = '';
    draft.images = [];
    draft.elements = [];
    const sent = new Set(chips.map((f) => f.id));
    draft.files = draft.files.filter((f) => !sent.has(f.id));
  }

  // The task of a new agent, with files.
  $effect(() => {
    if (ui.sendDraft !== k) return;
    ui.sendDraft = null;
    untrack(() => void send('auto'));
  });

  function edit(e: Outgoing) {
    fleet.discard(k, e.id);
    ui.restoreDraft(k, e.draft);
    ta?.focus();
  }

  async function abort() {
    try {
      await fleet.call('agents.abort', { id: a.id }, a.hostId);
    } catch (err) {
      ui.error('Abort failed', err);
    }
  }

  async function removeQueued(queue: 'steering' | 'followUp', message: string) {
    const id = `${queue}:${message}`;
    removing[id] = true;
    try {
      const { removed } = await fleet.call('agents.removeQueued', { id: a.id, queue, message }, a.hostId);
      if (!removed) ui.toast('info', 'Already delivered to the agent');
    } catch (err) {
      ui.error('Could not remove the message', err);
    } finally {
      delete removing[id];
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (menuOpen && menu && !e.isComposing) {
      const n = menu.options.length;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        if (n) slashActive = (slashActive + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        dismissedFor = draft.text;
        return;
      }
      const option = menu.options[slashActive];
      if (e.key === 'Tab' && option) {
        e.preventDefault();
        pick(slashActive);
        return;
      }
      // Enter completes; it runs the command once nothing is left to type.
      if (e.key === 'Enter' && !e.shiftKey && option && !(option.complete && option.insert === draft.text.trimEnd())) {
        e.preventDefault();
        if (option.complete) {
          draft.text = option.insert;
          void send();
        } else pick(slashActive);
        return;
      }
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
    } else if (e.key === 'Escape' && running) {
      e.preventDefault();
      void abort();
    }
  }

  /** Files dropped on the chat. */
  export function take(files: Promise<Picked>) {
    if (readonly) return ui.toast('info', 'Not attached', 'This agent is archived and read-only.');
    void attach(draft, files);
    ta?.focus();
  }

  function onpaste(e: ClipboardEvent) {
    const files = pasted(e);
    if (files) void attach(draft, files);
  }

  async function setModel(model: string) {
    try {
      fleet.agents[k] = await fleet.call('agents.setModel', { id: a.id, model }, a.hostId);
    } catch (err) {
      ui.error('Could not switch model', err);
    }
  }

  async function setThinking(select: HTMLSelectElement) {
    try {
      fleet.agents[k] = await fleet.call('agents.setThinking', { id: a.id, level: select.value }, a.hostId);
    } catch (err) {
      ui.error('Could not change thinking level', err);
    }
    // The model may lack the chosen level: when the old one stays, nothing re-renders the select.
    await tick();
    select.value = a.thinking ?? '';
  }

  // Esc outside the composer aborts only when nothing else has focus (no button, field, menu,
  // drawer or dialog could be the intended target of the key).
  function onWindowKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !running || ui.dialog || ui.paletteOpen || ui.drawerOpen || e.defaultPrevented) return;
    if (e.target === document.body) void abort();
  }
</script>

<svelte:window onkeydown={onWindowKey} />

{#if readonly}
  <div class="ro faint">This agent is archived and read-only.</div>
{:else}
  {#if queued.length || outgoing.length}
    <div class="queued">
      {#each queued as q, i (i)}
        <div class="qrow">
          <span class="qk">{q.kind}</span><span class="ellipsis">{q.t}</span>
          {#if q.removable}
            <button
              class="btn ghost icon sm qx"
              title="Remove"
              aria-label="Remove queued message"
              disabled={removing[`${q.queue}:${q.t}`]}
              onclick={() => removeQueued(q.queue, q.t)}><X size={12} /></button
            >
          {/if}
        </div>
      {/each}
      {#each outgoing as e (e.id)}
        {#if e.state === 'failed'}
          <div class="qrow failed" role="alert">
            <span class="qk">{e.mode === 'steer' ? 'Steer' : 'Queued'}</span><span class="ellipsis">{e.text}</span>
          </div>
          <div class="qfail">
            <span class="ellipsis">{e.error ?? 'Not sent'}</span>
            <button class="btn sm retry" onclick={() => fleet.retry(k, e.id)}>Retry</button>
            <button class="btn sm" onclick={() => edit(e)}>Edit</button>
            <button class="btn sm" onclick={() => fleet.discard(k, e.id)}>Discard</button>
          </div>
        {:else}
          <div class="qrow pending" aria-busy="true">
            <span class="qk">{e.mode === 'steer' ? 'Steer' : 'Queued'}</span><span class="ellipsis">{e.text}</span><span class="spinner"></span>
          </div>
        {/if}
      {/each}
    </div>
  {/if}
  {#if offerFresh}
    <div class="ctx">
      <span class="ctx-s ellipsis" title="The agent's session re-reads its whole context on every request. A new task rarely needs it: a fresh session starts with a short handoff note, and the earlier conversation stays readable.">
        {`Context ${compact(a.contextTokens)} · idle ${ago(a.lastActivityAt, now.value)}`}
      </span>
      <div class="seg" role="radiogroup" aria-label="Context for the next message">
        <button role="radio" aria-checked={context === 'fresh'} class:on={context === 'fresh'} onclick={() => (contextPick = 'fresh')} title="New task: a fresh session with a handoff note. You can go back after the first answer."
          >Fresh start</button
        >
        <button role="radio" aria-checked={context === 'keep'} class:on={context === 'keep'} onclick={() => (contextPick = 'keep')} title="Follow-up: the message goes into the whole conversation so far"
          >Keep context</button
        >
      </div>
    </div>
  {/if}
  <div class="composer">
    {#if draft.images.length || draft.elements.length || draft.files.length}
      <div class="attach">
        {#each draft.elements as el (el.id)}
          <div class="chip-el" title={el.inspect.selector}>
            {#if el.inspect.screenshot}<img src="data:image/png;base64,{el.inspect.screenshot}" alt="" />{:else}<MousePointerClick size={13} />{/if}
            <span class="mono ellipsis">&lt;{el.inspect.tag}&gt; {el.inspect.selector}</span>
            <button aria-label="Remove element" onclick={() => (draft.elements = draft.elements.filter((x) => x.id !== el.id))}><X size={12} /></button>
          </div>
        {/each}
        {#each draft.images as im (im.id)}
          <div class="chip-el">
            <img src="data:{im.image.mimeType};base64,{im.image.data}" alt="" />
            <span class="ellipsis">{im.name}</span>
            <button aria-label="Remove image" onclick={() => (draft.images = draft.images.filter((x) => x.id !== im.id))}><X size={12} /></button>
          </div>
        {/each}
        {#each draft.files as f (f.id)}
          <FileChip
            name={f.name}
            size={bytes(f.size)}
            count={f.folder ? f.entries.length : undefined}
            title="{f.name}: uploaded to the agent's host when you send"
            disabled={!!draft.upload}
            onremove={() => (draft.files = draft.files.filter((x) => x.id !== f.id))}
          />
        {/each}
        {#if draft.upload}
          {@const up = draft.upload}
          <div class="upl">
            <span>{up.cancelled ? 'Cancelling…' : 'Uploading…'}</span>
            <progress max={up.total || 1} value={up.sent} aria-label="Upload"></progress>
            <span class="num">{bytes(up.sent)} / {bytes(up.total)}</span>
            <button class="btn sm" disabled={up.cancelled} onclick={() => (up.cancelled = true)}>Cancel</button>
          </div>
        {/if}
      </div>
    {/if}
    {#if menuOpen}<SlashMenu {menu} active={slashActive} loading={commandsLoading} onpick={pick} />{/if}
    <textarea
      bind:this={ta}
      bind:value={draft.text}
      readonly={!!draft.upload}
      rows="1"
      placeholder={a.paused?.reserve ? 'Message the agent… It starts at once' : a.paused ? 'Message the agent… It gets it when the limit is over' : running ? (mode === 'steer' ? 'Steer the agent mid-turn…' : 'Queue a follow-up for after this turn…') : 'Message the agent…  (/ for commands, Enter to send, Shift+Enter for a newline)'}
      role="combobox"
      aria-expanded={menuOpen}
      aria-controls={menuOpen ? 'slash-menu' : undefined}
      aria-activedescendant={menuOpen && menu?.options.length ? `slash-opt-${slashActive}` : undefined}
      aria-autocomplete="list"
      {onkeydown}
      {onpaste}
    ></textarea>
    <div class="bar">
      <button class="btn ghost icon sm" title="Attach files of any type (or drop or paste them)" aria-label="Attach files" onclick={() => fileInput?.click()}><Paperclip size={14} /></button>
      <input
        type="file"
        multiple
        hidden
        bind:this={fileInput}
        onchange={(e) => {
          void attach(draft, pickedFiles(e.currentTarget.files));
          e.currentTarget.value = '';
        }}
      />
      <ModelPicker bind:this={picker} {models} value={a.model ?? ''} onselect={setModel} onopen={() => refreshModels()} loading={!models.length} error={modelsError} />
      <select class="mini think" value={a.thinking ?? ''} onchange={(e) => setThinking(e.currentTarget)} title="Thinking level" aria-label="Thinking level">
        {#if !a.thinking}<option value="">Thinking: default</option>{/if}
        {#each THINKING as t (t)}<option value={t}>Thinking: {t}</option>{/each}
        {#if a.thinking && !THINKING.includes(a.thinking)}<option value={a.thinking}>Thinking: {a.thinking}</option>{/if}
      </select>
      <div class="grow"><UsageMeter host={a.hostId} model={a.model} {running} /></div>
      {#if running}
        <div class="seg" role="radiogroup" aria-label="Delivery">
          <button role="radio" aria-checked={mode === 'steer'} class:on={mode === 'steer'} onclick={() => (mode = 'steer')} title="Interrupt after the current tool call">Steer</button>
          <button role="radio" aria-checked={mode === 'followUp'} class:on={mode === 'followUp'} onclick={() => (mode = 'followUp')} title="Deliver when the turn ends">Queue</button>
        </div>
        <button class="btn sm stop" onclick={abort} title="Abort (Esc)" aria-label="Stop"><Square size={11} fill="currentColor" /><span class="stop-l">Stop</span></button>
      {/if}
      <button class="btn primary icon sm send" disabled={!canSend} onclick={() => send()} title="Send (Enter)" aria-label="Send">
        <ArrowUp size={15} />
      </button>
    </div>
  </div>
{/if}

<style>
  .ro {
    padding: 12px;
    text-align: center;
    border: 1px dashed var(--border-strong);
    border-radius: var(--r-lg);
    font-size: var(--fs-sm);
  }
  .queued {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
    font-size: var(--fs-sm);
  }
  .qrow {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    color: var(--text-2);
  }
  .qrow .ellipsis {
    flex: 1;
  }
  .qx {
    flex: none;
    width: 20px;
    height: 20px;
  }
  .qrow.pending {
    align-items: center;
    opacity: 0.6;
  }
  .qrow .spinner {
    flex: none;
    width: 10px;
    height: 10px;
    border-width: 1.5px;
  }
  .qrow.failed {
    color: var(--red);
  }
  .qfail {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    padding-left: 2px;
    color: var(--red);
    font-size: var(--fs-xs);
  }
  .qfail .ellipsis {
    flex: 1;
  }
  .qfail .btn {
    flex: none;
    height: 20px;
    font-size: var(--fs-xs);
  }
  .qfail .retry {
    color: var(--accent-text);
  }
  .qk {
    flex: none;
    color: var(--accent-text);
    font-size: var(--fs-xs);
    font-weight: 600;
    line-height: 19px;
  }
  .ctx {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-width: 0;
    padding: 0 4px 0 6px;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .ctx-s {
    min-width: 0;
  }
  .ctx .seg {
    flex: none;
  }
  .composer {
    position: relative;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    background: var(--bg-1);
    transition:
      border-color var(--t-fast) var(--ease),
      box-shadow var(--t-fast) var(--ease);
  }
  .composer:focus-within {
    border-color: color-mix(in srgb, var(--accent) 60%, var(--border-strong));
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  textarea {
    display: block;
    width: 100%;
    min-height: 44px;
    padding: 11px 12px 4px;
    border: 0;
    outline: none;
    background: transparent;
    resize: none;
    line-height: 1.5;
  }
  textarea::placeholder {
    color: var(--text-3);
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px 6px 6px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  /* A long model name is cut before the used share goes. */
  .grow:has(:global(.usage)) {
    flex-basis: 72px;
  }
  .mini {
    max-width: 170px;
    height: 24px;
    padding: 0 6px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .mini:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .seg {
    display: flex;
    padding: 2px;
    border-radius: var(--r);
    background: var(--bg-3);
  }
  .seg button {
    height: 20px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 500;
    cursor: pointer;
  }
  .seg button.on {
    background: var(--bg);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border-strong);
  }
  .stop {
    color: var(--red);
  }
  .send {
    width: 28px;
    height: 28px;
    border-radius: 8px;
  }
  .attach {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px 8px 0;
  }
  .chip-el {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 280px;
    height: 30px;
    padding: 0 4px 0 3px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg-2);
    font-size: var(--fs-xs);
  }
  .chip-el img {
    width: 24px;
    height: 24px;
    object-fit: cover;
    border-radius: 3px;
    background: var(--bg-3);
  }
  .chip-el button {
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    flex: none;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .chip-el button:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .upl {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    color: var(--text-2);
    font-size: var(--fs-xs);
  }
  progress {
    flex: 1;
    min-width: 40px;
    height: 4px;
    border: 0;
    border-radius: 2px;
    background: var(--border);
    appearance: none;
    overflow: hidden;
  }
  progress::-webkit-progress-bar {
    background: transparent;
  }
  progress::-webkit-progress-value {
    background: var(--accent);
  }
  progress::-moz-progress-bar {
    background: var(--accent);
  }
  @container (max-width: 520px) {
    .mini {
      max-width: 110px;
    }
    .think,
    .stop-l {
      display: none;
    }
  }
</style>
