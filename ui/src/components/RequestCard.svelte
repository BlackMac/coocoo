<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import type { AskAnswer, AskUiPayload, UiRequest, UiResponse } from '../lib/protocol';
  import { foreignImages } from '../lib/foreignImages';
  import { formChoice, formData, formHead, sanitizeForm } from '../lib/form';
  import { MessageSquareText, Check, KeyRound } from '../lib/icons';
  import SecretRequest from './SecretRequest.svelte';
  import { href } from '../lib/router.svelte';

  /**
   * `embedded`: inside a card of “Needs you”, which shows the title, who asks and `Dismiss` itself.
   * What the agent recommends is preselected, the button names what it sends, and `extra` stands
   * next to it.
   */
  let { request, host, embedded = false, extra }: { request: UiRequest; host: string; embedded?: boolean; extra?: Snippet } = $props();

  const p = $derived(request.payload);
  let busy = $state(false);
  let text = $state(untrack(() => (request.payload.method === 'editor' ? (request.payload.prefill ?? '') : '')));
  // ask: per-question selection + free text
  let picked = $state<Record<string, string[]>>(
    untrack(() => {
      const start: Record<string, string[]> = {};
      if (embedded && request.payload.method === 'ask') {
        for (const q of request.payload.questions) if (q.recommended !== undefined && q.options[q.recommended]) start[q.id] = [q.options[q.recommended].label];
      }
      return start;
    }),
  );
  let custom = $state<Record<string, string>>({});
  /** Embedded cards reveal the free-text field on demand. */
  let otherOpen = $state<Record<string, boolean>>({});
  /** embedded `select`: chosen, not sent yet. */
  let choice = $state<string>();
  /** What a form that is a single choice would send; undefined for others. */
  let formAnswer = $state<string>();
  // form: the agent's HTML form, rendered from an allowlist (lib/form.ts)
  let formHost = $state<HTMLDivElement>();
  let formEl: HTMLFormElement | undefined;
  $effect(() => {
    if (p.method !== 'form' || !formHost) return;
    const form = sanitizeForm(p.html);
    // Enter in a text field submits like the button (native submit would reload nothing useful).
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      submitForm();
    });
    const answers = () => (formAnswer = formChoice(form));
    form.addEventListener('input', answers);
    form.addEventListener('change', answers);
    if (embedded) formHead(form)?.classList.add('sr-only');
    formHost.replaceChildren(form);
    formEl = form;
    answers();
  });

  function submitForm() {
    if (!formEl?.reportValidity()) return;
    void respond({ data: formData(formEl) });
  }

  /** The request is answered: take it off the list now (`agent.requestResolved` follows). */
  const drop = () => fleet.dropRequest(host, request);

  async function respond(response: UiResponse) {
    if (busy) return;
    busy = true;
    try {
      await fleet.respond(host, request, response);
    } catch (err) {
      ui.error('Could not send the answer', err);
    } finally {
      busy = false;
    }
  }

  function toggle(qid: string, label: string, multi: boolean) {
    // The button names one answer, so there is one.
    if (embedded && !multi) custom[qid] = '';
    const cur = picked[qid] ?? [];
    picked[qid] = multi ? (cur.includes(label) ? cur.filter((l) => l !== label) : [...cur, label]) : cur[0] === label ? [] : [label];
  }

  function submitAsk(payload: AskUiPayload) {
    const answers: AskAnswer[] = payload.questions.map((q) => {
      const c = custom[q.id]?.trim();
      return { id: q.id, selectedOptions: picked[q.id] ?? [], ...(c ? { customInput: c } : {}) };
    });
    void respond({ answers });
  }

  /** `Send “Tuesday at 9:00”`; what is too long for a button is only `Send answer`. */
  const send = (what: string | undefined) => (embedded && what && what.length <= 40 ? `Send “${what}”` : 'Send answer');
  const askAnswer = $derived.by(() => {
    if (p.method !== 'ask' || p.questions.length !== 1) return undefined;
    const q = p.questions[0];
    return [...(picked[q.id] ?? []), custom[q.id]?.trim() ?? ''].filter(Boolean).join(', ');
  });

  const askReady = $derived(
    p.method === 'ask' && p.questions.every((q) => (picked[q.id]?.length ?? 0) > 0 || !!custom[q.id]?.trim()),
  );

  function onTextKey(e: KeyboardEvent, multiline: boolean) {
    if (e.key === 'Enter' && (!multiline || e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void respond({ value: text });
    }
  }
</script>

<div class="req" class:embedded>
  {#if !embedded}
  <div class="head">
    {#if p.method === 'secret'}<KeyRound size={14} />{:else}<MessageSquareText size={14} />{/if}
    <span class="kind">{p.method === 'secret' ? 'Secret requested' : p.method === 'ask' ? (p.questions.length > 1 ? `${p.questions.length} questions` : 'Question') : p.method === 'form' ? 'Question' : p.method === 'confirm' ? 'Confirmation' : p.method === 'select' && p.approval ? 'Approval requested' : 'Input requested'}</span>
    <button class="btn ghost sm dismiss" disabled={busy} onclick={() => respond({ cancelled: true })}>{p.method === 'secret' ? 'Decline' : 'Dismiss'}</button>
  </div>
  {#if request.relay}
    <div class="relay">
      Passed on from <a href={href({ name: 'agent', host: request.relay.hostId ?? host, id: request.relay.agentId })}>{request.relay.agentTitle}</a>{request.relay.hostId ? ` on ${fleet.host(request.relay.hostId)?.name ?? request.relay.hostId}` : ''}; your answer goes to it.
    </div>
    {#if request.relay.note}<blockquote class="note">{request.relay.note}</blockquote>{/if}
  {/if}
  {/if}

  {#if p.method === 'secret'}
    <SecretRequest {request} {host} compact={embedded} ondone={drop} />
    {#if extra}<div class="actions">{@render extra()}</div>{/if}
  {:else if p.method === 'ask'}
    {#each p.questions as q (q.id)}
      <fieldset class="q">
        <legend class:sr-only={embedded && p.questions.length === 1}>
          {#if q.header}<span class="chip">{q.header}</span>{/if}
          <span class="qt">{q.question}</span>
          {#if q.multi}<span class="faint">· choose any</span>{/if}
        </legend>
        <div class="opts">
          {#each q.options as o, i (o.label)}
            {@const on = picked[q.id]?.includes(o.label)}
            <button type="button" class="opt" class:on aria-pressed={on} onclick={() => toggle(q.id, o.label, !!q.multi)}>
              <span class="mark" class:multi={q.multi}>{#if on}<Check size={11} strokeWidth={3} />{/if}</span>
              <span class="ot">
                <span class="ol">{o.label}{#if q.recommended === i}<span class="rec">Recommended</span>{/if}</span>
                {#if o.description}<span class="od">{o.description}</span>{/if}
              </span>
            </button>
          {/each}
          {#if embedded && !otherOpen[q.id]}
            <button type="button" class="opt" onclick={() => (otherOpen[q.id] = true)}><span class="mark" class:multi={q.multi}></span><span class="ot faint">Other…</span></button>
          {/if}
        </div>
        {#if !embedded || otherOpen[q.id]}
          <!-- svelte-ignore a11y_autofocus -->
          <input class="input other" placeholder="Other — type your own answer" bind:value={custom[q.id]} autofocus={embedded} oninput={() => embedded && !q.multi && custom[q.id]?.trim() && (picked[q.id] = [])} />
        {/if}
      </fieldset>
    {/each}
    <div class="actions">
      <button class="btn primary sm" disabled={!askReady || busy} onclick={() => submitAsk(p as AskUiPayload)}>{embedded ? send(askAnswer) : 'Send answers'}</button>
      {@render extra?.()}
    </div>
  {:else if p.method === 'form'}
    <div class="form" bind:this={formHost} use:foreignImages></div>
    <div class="actions">
      <button class="btn primary sm" disabled={busy} onclick={submitForm}>{send(formAnswer)}</button>
      {@render extra?.()}
    </div>
  {:else if p.method === 'select'}
    {#if !embedded}<div class="title">{p.title}</div>{/if}
    <div class="opts">
      {#each p.options as o, i (o)}
        <button type="button" class="opt" class:on={choice === o} disabled={busy} onclick={() => (embedded ? (choice = o) : respond({ value: o }))}>
          {#if embedded}<span class="mark">{#if choice === o}<Check size={11} strokeWidth={3} />{/if}</span>{/if}
          <span class="ot">
            <span class="ol">{o}</span>
            {#if p.optionDetails?.[i]?.description}<span class="od">{p.optionDetails[i].description}</span>{/if}
          </span>
        </button>
      {/each}
    </div>
    {#if embedded}
      <div class="actions">
        <button class="btn primary sm" disabled={busy || choice === undefined} onclick={() => respond({ value: choice! })}>{send(choice)}</button>
        {@render extra?.()}
      </div>
    {/if}
  {:else if p.method === 'confirm'}
    {#if !embedded}<div class="title">{p.title}</div>{/if}
    {#if p.message}<div class="msg">{p.message}</div>{/if}
    <div class="actions">
      <button class="btn sm" disabled={busy} onclick={() => respond({ confirmed: false })}>{p.noLabel ?? 'No'}</button>
      <button class="btn sm" class:primary={!p.danger} class:destructive={p.danger} disabled={busy} onclick={() => respond({ confirmed: true })}>{p.yesLabel ?? 'Yes'}</button>
      {@render extra?.()}
    </div>
  {:else if p.method === 'input'}
    {#if !embedded}<div class="title">{p.title}</div>{/if}
    <div class="inline">
      <input class="input" bind:value={text} placeholder={p.placeholder ?? ''} onkeydown={(e) => onTextKey(e, false)} />
      <button class="btn primary sm" disabled={busy} onclick={() => respond({ value: text })}>Send</button>
      {@render extra?.()}
    </div>
  {:else if p.method === 'editor'}
    {#if !embedded}<div class="title">{p.title}</div>{/if}
    <textarea class="textarea mono" rows={embedded ? 3 : 8} bind:value={text} onkeydown={(e) => onTextKey(e, true)}></textarea>
    <div class="actions">
      <span class="hint">⌘↵ to send</span>
      <button class="btn primary sm" disabled={busy} onclick={() => respond({ value: text })}>Send</button>
      {@render extra?.()}
    </div>
  {/if}
</div>

<style>
  .req {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 14px;
    border: 1px solid color-mix(in srgb, var(--amber) 35%, var(--border));
    border-radius: var(--r-lg);
    background: color-mix(in srgb, var(--amber) 5%, var(--bg-1));
  }
  .req.embedded {
    padding: 0;
    border: 0;
    border-radius: 0;
    background: transparent;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 7px;
    color: var(--amber);
    font-size: var(--fs-xs);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .relay {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .relay a {
    color: inherit;
    font-weight: 600;
  }
  .note {
    margin: 0;
    padding-left: 10px;
    border-left: 2px solid var(--border);
    color: var(--text-2);
    white-space: pre-wrap;
  }
  .dismiss {
    margin-left: auto;
    text-transform: none;
    letter-spacing: 0;
  }
  .title {
    font-weight: 500;
  }
  .msg {
    color: var(--text-2);
    white-space: pre-wrap;
  }
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 7px;
    min-width: 0;
  }
  legend {
    display: flex;
    align-items: baseline;
    gap: 6px;
    flex-wrap: wrap;
    padding: 0;
    margin-bottom: 7px;
  }
  .qt {
    font-weight: 500;
  }
  .opts {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .opt {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    padding: 7px 10px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition:
      border-color var(--t-fast) var(--ease),
      background var(--t-fast) var(--ease);
  }
  .opt:hover:not(:disabled) {
    border-color: var(--text-3);
  }
  .opt.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .mark {
    display: grid;
    place-items: center;
    flex: none;
    width: 14px;
    height: 14px;
    margin-top: 2px;
    border: 1.5px solid var(--text-3);
    border-radius: 50%;
    color: #fff;
  }
  .mark.multi {
    border-radius: 3px;
  }
  .on .mark {
    border-color: var(--accent);
    background: var(--accent);
  }
  .ot {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .ol {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 500;
  }
  .od {
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .rec {
    padding: 0 5px;
    border-radius: 99px;
    background: var(--green-soft);
    color: var(--green);
    font-size: 10px;
    font-weight: 600;
  }
  .other {
    height: 28px;
  }
  .actions,
  .inline {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 6px;
  }
  .embedded .actions {
    justify-content: flex-start;
  }
  /* Same boxes for the radio buttons of an agent's form. */
  .embedded .form :global(label:has(input[type='radio'])) {
    align-items: center;
    padding: 7px 10px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg);
  }
  .embedded .form :global(label:has(input[type='radio']:checked)) {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  @media (max-width: 640px) {
    .embedded .opt,
    .embedded .form :global(label:has(input[type='radio'])) {
      min-height: 44px;
      align-items: center;
    }
    .embedded .mark {
      margin-top: 0;
    }
    .embedded .actions :global(.btn),
    .embedded .inline :global(.btn),
    .embedded :is(.input, .form :global(:is(input:not([type='radio'], [type='checkbox']), select))) {
      height: 44px;
    }
    .embedded .actions :global(.btn.primary) {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
    }
  }
  .actions .hint {
    margin-right: auto;
  }
  .destructive {
    border-color: var(--red);
    color: var(--red);
  }
  .inline .input {
    flex: 1;
  }
  /* The agent's form (no classes of its own: plain elements, styled here). */
  .form :global(form) {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .form :global(p) {
    margin: 0;
  }
  .form :global(:is(ul, ol)) {
    margin: 0;
    padding-left: 20px;
  }
  .form :global(fieldset) {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  .form :global(legend) {
    margin-bottom: 4px;
    font-weight: 500;
  }
  .form :global(label) {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 3px 0;
    cursor: pointer;
  }
  .form :global(label:has(input[type='text'], input:not([type]), select, textarea, input[type='number'], input[type='date'], input[type='email'], input[type='url'])) {
    flex-wrap: wrap;
  }
  .form :global(input[type='radio']),
  .form :global(input[type='checkbox']) {
    flex: none;
    accent-color: var(--accent);
  }
  .form :global(:is(input:not([type='radio'], [type='checkbox']), select, textarea)) {
    flex: 1;
    min-width: 160px;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text);
  }
  .form :global(textarea) {
    height: auto;
    min-height: 64px;
    padding: 6px 8px;
  }
  .form :global(label.other input[type='text']) {
    max-width: 360px;
  }
  /* A `<booldeck>`: one block per yes/no card. */
  .form :global(.deck) {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .form :global(fieldset.card) {
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--r);
  }
  .form :global(.verdict) {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 18px;
  }
  .form :global(pre) {
    margin: 0;
    padding: 8px 10px;
    overflow-x: auto;
    border-radius: var(--r);
    background: var(--bg);
    font-size: var(--fs-sm);
  }
  .form :global(code) {
    font-family: var(--mono);
    font-size: 0.92em;
  }
  .form :global(table) {
    border-collapse: collapse;
    font-size: var(--fs-sm);
  }
  .form :global(:is(th, td)) {
    padding: 4px 8px;
    border: 1px solid var(--border);
    text-align: left;
  }
  .form :global(:is(img, svg)) {
    max-width: 100%;
    height: auto;
  }
</style>
