<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { formSummary } from '../lib/form';
  import { ago } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { copy, type MenuItem } from '../lib/menus';
  import { linkHost, prNumber, putOff, STALE_MS, tomorrow, type NeedsItem } from '../lib/needs';
  import { parseError } from '../lib/providerError';
  import { href, router } from '../lib/router.svelte';
  import { track } from '../lib/track';
  import { ui } from '../lib/ui.svelte';
  import { BellOff, Check, CircleAlert, Clock, Copy, Ellipsis, ExternalLink, ListChecks, MessageSquareText, RotateCcw, TriangleAlert, X } from '../lib/icons';
  import Menu from './Menu.svelte';
  import RequestCard from './RequestCard.svelte';

  // One thing that waits for the user: a dialog, a decision, a to-do or a stopped agent. Texts of
  // agents are plain text here, and a link shows where it leads.
  // `open`: with the answers; else a button that opens them (`onopen`).
  let { item, open = true, onopen, index }: { item: NeedsItem; open?: boolean; onopen?: () => void; index?: number } = $props();

  const need = $derived(item.need);
  const urgent = $derived(!!need?.urgent);
  const p = $derived(item.request?.payload);
  const project = $derived(need?.projectName ?? fleet.project(item.host, item.agent?.projectId)?.name ?? fleet.host(item.host)?.name);
  const agentHref = $derived(item.agent ? href({ name: 'agent', host: item.host, id: item.agent.id }) : undefined);
  const agentName = $derived(item.agent ? fleet.nameOf(item.agent) : need?.author.title);
  const canPutOff = $derived(!urgent && !item.offline && fleet.needsSupported(item.host));
  const isOff = $derived(putOff(item, now.value));

  const title = $derived.by(() => {
    if (need) return need.title;
    if (item.kind === 'stopped') return `${agentName} stopped`;
    if (!p) return 'Question';
    if (p.method === 'secret') return `${p.name} is needed`;
    if (p.method === 'form') return formSummary(p.html);
    if (p.method !== 'ask') return p.title;
    return p.questions.length === 1 ? p.questions[0].question : `${p.questions.length} questions`;
  });
  const reason = $derived.by(() => {
    if (need) return [need.urgent, need.reason].filter(Boolean).join(' ');
    if (item.kind === 'stopped') return item.agent?.error ? parseError(item.agent.error).title : 'Its last turn failed.';
    if (item.note?.text) return `${item.note.from ? fleet.nameOf(item.note.from) : 'The coordinator'}: ${item.note.text}`;
    return undefined;
  });
  const KIND = { question: 'Question', decision: 'Decision', todo: 'To do', stopped: 'Stopped' };
  const Icon = $derived(urgent ? TriangleAlert : item.kind === 'todo' ? ListChecks : item.kind === 'stopped' ? CircleAlert : MessageSquareText);

  /** Who gets the answer: the agent, or its project's coordinator when it is gone. */
  const receiver = $derived.by(() => {
    if (!need) return undefined;
    if (item.agent && item.agent.status !== 'stopped') return agentName;
    const c = need.projectHost ? undefined : fleet.coordinator(item.host, need.projectId);
    const lead = c?.enabled ? fleet.agent(item.host, c.agentId) : undefined;
    return lead && fleet.nameOf(lead);
  });
  /** Nobody looks after it: ask the user whether it still matters. */
  const stale = $derived(!!need && !need.urgent && now.value - need.updatedAt > STALE_MS && !(need.projectId && !need.projectHost && fleet.coordinator(item.host, need.projectId)?.enabled));

  // ─── The answer to a decision ──────────────────────────────────────────────────────────────
  let picked = $state<number | 'other'>(untrack(() => item.need?.recommended ?? 0));
  let own = $state('');
  const answer = $derived(picked === 'other' ? own.trim() : (need?.options?.[picked] ?? ''));

  let busy = $state(false);
  async function run(what: string, action: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    try {
      await action();
    } catch (err) {
      ui.error(what, err);
    } finally {
      busy = false;
    }
  }
  const send = () => run('Could not send the answer', () => fleet.answerNeed(need!, answer));
  const close = () => run('Could not close it', () => fleet.closeNeed(need!));
  const later = () => {
    track('needs.later', { meta: { kind: item.kind } });
    return run('Could not put it off', () => fleet.snooze(item, isOff ? undefined : tomorrow(Date.now())));
  };

  const menu = $derived.by<MenuItem[]>(() => {
    const items: MenuItem[] = [];
    if (item.agent) items.push({ label: 'Open chat', icon: MessageSquareText, run: () => router.go({ name: 'agent', host: item.host, id: item.agent!.id, ...(need ? { at: need.createdAt } : {}) }) });
    if (need?.link || need?.pr) items.push({ label: 'Copy link', icon: Copy, run: () => copy((need.link ?? need.pr)!) });
    if (item.offline) return items;
    if (urgent) items.push({ label: 'Not urgent', icon: BellOff, run: () => void run('Could not change it', () => fleet.touchNeed(need!, true)) });
    if (canPutOff) items.push({ label: isOff ? 'Back now' : 'Later (tomorrow, 8:00)', icon: isOff ? RotateCcw : Clock, run: () => void later() });
    if (need?.kind === 'decision') items.push({ label: 'Close without an answer', icon: X, run: () => void close() });
    if (item.request) items.push({ label: p?.method === 'secret' ? 'Decline' : 'Dismiss', icon: X, run: () => void run('Could not dismiss it', () => fleet.respond(item.host, item.request!, { cancelled: true })) });
    return items;
  });

  /** L on the focused card; Enter goes to the answer. */
  function onkeydown(e: KeyboardEvent & { currentTarget: HTMLElement }) {
    if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'l' && canPutOff) {
      e.preventDefault();
      void later();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (!open) onopen?.();
      else e.currentTarget.querySelector<HTMLElement>('.btn.primary:not(:disabled), .acts a, .acts .btn')?.focus();
    }
  }
</script>

{#snippet laterButton()}
  {#if canPutOff}<button class="btn ghost sm later" disabled={busy} title={isOff ? 'Back into the list' : 'Put off until tomorrow, 8:00'} onclick={later}>{isOff ? 'Back now' : 'Later'}</button>{/if}
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<article class="need" class:urgent class:offline={item.offline} data-kind={item.kind} data-q={index} tabindex="0" aria-label={title} {onkeydown}>
  <header>
    <Icon size={15} />
    <span class="kind">{urgent ? 'Urgent' : KIND[item.kind]}</span>
    <span class="project ellipsis">{project}</span>
    <span class="when num" title={new Date(item.ts).toLocaleString()}>{ago(item.ts, now.value)}</span>
    {#if menu.length}<Menu label="More" items={menu}>{#snippet trigger()}<Ellipsis size={15} />{/snippet}</Menu>{/if}
  </header>
  <h3>{title}</h3>
  {#if reason}<p class="reason">{reason}</p>{/if}
  {#if need?.solved}<p class="solved"><Check size={13} />{agentName} reports it as solved{need.solved.note ? `: ${need.solved.note}` : ''}</p>{/if}
  {#if item.kind === 'question'}
    <a class="waits" href={agentHref}><Clock size={13} /><span>Agent “{agentName}” is waiting</span></a>
  {/if}

  {#if item.offline}
    <p class="foot">{fleet.host(item.host)?.name ?? 'Its host'} is offline.</p>
  {:else if stale}
    <div class="acts">
      <span class="ask">Still relevant?</span>
      <button class="btn sm" disabled={busy} onclick={() => run('Could not keep it', () => fleet.touchNeed(need!))}>Yes</button>
      <button class="btn sm" disabled={busy} onclick={close}>No, close it</button>
    </div>
  {:else if !open}
    <div class="acts">
      <button class="btn sm wide" onclick={onopen}>Answer</button>
      {@render laterButton()}
    </div>
  {:else if item.request}
    <RequestCard request={item.request} host={item.host} embedded extra={laterButton} />
  {:else if need?.kind === 'decision'}
    <div class="opts" role="radiogroup" aria-label={title}>
      {#each need.options ?? [] as o, i (o)}
        <button type="button" class="opt" role="radio" aria-checked={picked === i} class:on={picked === i} onclick={() => (picked = i)}>
          <span class="mark">{#if picked === i}<Check size={11} strokeWidth={3} />{/if}</span>
          <span class="ol">{o}</span>
          {#if need.recommended === i}<span class="rec">Recommended</span>{/if}
        </button>
      {/each}
      {#if picked === 'other'}
        <!-- svelte-ignore a11y_autofocus -->
        <input class="input" placeholder="Your own answer" bind:value={own} autofocus maxlength="4000" onkeydown={(e) => e.key === 'Enter' && answer && void send()} />
      {:else}
        <button type="button" class="opt" role="radio" aria-checked="false" onclick={() => (picked = 'other')}><span class="mark"></span><span class="ol faint">Other…</span></button>
      {/if}
    </div>
    <div class="acts">
      <button class="btn primary sm" disabled={busy || !answer} onclick={send}>{answer && answer.length <= 40 ? `Send “${answer}”` : 'Send answer'}</button>
      {@render laterButton()}
    </div>
  {:else if need}
    <div class="acts">
      {#if urgent}<button class="btn primary sm" disabled={busy} onclick={close}>Done</button>{/if}
      {#if need.pr}<a class="btn sm wide" href={need.pr} target="_blank" rel="noopener noreferrer"><ExternalLink size={13} />Open {prNumber(need.pr)}</a>{/if}
      {#if urgent}
        {#if agentHref}<a class="btn sm" href={agentHref}>Open chat</a>{/if}
      {:else}
        <button class="btn sm" class:wide={!need.pr} disabled={busy} onclick={close}>Done</button>
      {/if}
      {@render laterButton()}
    </div>
  {:else}
    <div class="acts">
      <a class="btn sm wide" href={agentHref}>Open chat</a>
      {@render laterButton()}
    </div>
  {/if}

  {#if need?.link}<a class="link" href={need.link} target="_blank" rel="noopener noreferrer" title={need.link}><ExternalLink size={12} /><span class="ellipsis">{linkHost(need.link)}</span></a>{/if}
  {#if !item.offline && open && need?.kind === 'decision' && receiver}<p class="foot">Your answer goes to {receiver}.</p>{/if}
</article>

<style>
  .need {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
    overflow-wrap: anywhere;
  }
  .need:focus-visible {
    outline-offset: 0;
    border-radius: var(--r-lg);
  }
  .urgent {
    border-color: color-mix(in srgb, var(--red) 60%, var(--border));
    background: color-mix(in srgb, var(--red) 9%, var(--bg-1));
  }
  header {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    min-height: 24px;
    color: var(--amber);
    font-size: var(--fs-sm);
  }
  header > :global(svg) {
    flex: none;
  }
  [data-kind='todo'] header {
    color: var(--blue);
  }
  .urgent header,
  [data-kind='stopped'] header {
    color: var(--red);
  }
  .kind {
    flex: none;
    font-size: var(--fs-xs);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .project {
    flex: 1;
    color: var(--text-2);
  }
  .when {
    flex: none;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  h3 {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 1.4;
  }
  p {
    margin: 0;
  }
  .reason {
    color: var(--text-2);
  }
  .waits,
  .solved {
    display: flex;
    align-items: baseline;
    gap: 6px;
    font-size: var(--fs-sm);
  }
  .waits {
    color: var(--amber);
  }
  .waits:hover span {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .solved {
    color: var(--green);
  }
  .waits > :global(svg),
  .solved > :global(svg) {
    flex: none;
    align-self: center;
  }
  .opts {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 7px 10px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  .opt:hover {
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
    width: 16px;
    height: 16px;
    border: 1.5px solid var(--text-3);
    border-radius: 50%;
    color: #fff;
  }
  .on .mark {
    border-color: var(--accent);
    background: var(--accent);
  }
  .ol {
    flex: 1;
    min-width: 0;
  }
  .rec {
    flex: none;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--green-soft);
    color: var(--green);
    font-size: 10.5px;
    font-weight: 600;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    /* In a row of cards the buttons stand at the same height. */
    margin-top: auto;
    padding-top: 2px;
  }
  .acts .btn.primary {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .ask {
    margin-right: auto;
    color: var(--amber);
    font-weight: 500;
  }
  .later {
    margin-left: auto;
  }
  .link,
  .foot {
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .link {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    align-self: flex-start;
    max-width: 100%;
  }
  .link:hover {
    color: var(--text-2);
    text-decoration: underline;
  }
  .offline {
    opacity: 0.55;
  }
  @media (max-width: 640px) {
    .need {
      gap: 10px;
      padding: 14px;
    }
    h3 {
      font-size: var(--fs-lg);
    }
    .need :global(.menu > .btn) {
      width: 44px;
      height: 44px;
      margin: -10px -12px -10px 0;
    }
    .opt {
      min-height: 44px;
    }
    .opts .input,
    .acts .btn,
    .later {
      height: 44px;
      font-size: var(--fs);
      padding: 0 14px;
    }
    .acts .primary,
    .acts .wide {
      flex: 1;
    }
    .link {
      min-height: 32px;
    }
  }
</style>
