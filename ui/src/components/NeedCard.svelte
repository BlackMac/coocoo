<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { formSummary } from '../lib/form';
  import { ago } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { copy, type MenuItem } from '../lib/menus';
  import { backLabel, conflictLine, dueDay, dueLabel, laterUntil, linkHost, overdue, prNumber, putOff, STALE_MS, dayOf, type NeedsItem } from '../lib/needs';
  import type { Need } from '../lib/protocol';
  import { parseError } from '../lib/providerError';
  import { href, router } from '../lib/router.svelte';
  import { track } from '../lib/track';
  import { ui } from '../lib/ui.svelte';
  import { ArrowRight, BellOff, CalendarClock, Check, CircleAlert, Clock, Copy, Ellipsis, ExternalLink, GitMerge, ListChecks, MessageSquareText, NotebookPen, RotateCcw, TriangleAlert, X } from '../lib/icons';
  import { loadNeedPicture } from '../lib/files.svelte';
  import Menu from './Menu.svelte';
  import NeedCardView from './NeedCardView.svelte';
  import Pictures from './Pictures.svelte';
  import RefusalBar from '../agent/RefusalBar.svelte';
  import RequestCard from './RequestCard.svelte';

  // One thing that waits for the user: a dialog, a decision, a to-do or a stopped agent. Texts of
  // agents are plain text here, and a link shows where it leads, whatever its label says.
  // `open`: with the answers; else a button that opens them (`onopen`).
  let { item, open = true, onopen, index }: { item: NeedsItem; open?: boolean; onopen?: () => void; index?: number } = $props();

  const need = $derived(item.need);
  const urgent = $derived(!!need?.urgent);
  const p = $derived(item.request?.payload);
  const project = $derived(need?.projectName ?? fleet.project(item.host, item.agent?.projectId)?.name ?? fleet.host(item.host)?.name);
  const agentHref = $derived(item.agent ? href({ name: 'agent', host: item.host, id: item.agent.id }) : undefined);
  const agentName = $derived(item.agent ? fleet.nameOf(item.agent) : need?.author.title);
  /** When “Later” would bring it back; nothing when it is due before that makes sense. */
  const until = $derived(laterUntil(need, now.value));
  const mayPutOff = $derived(!urgent && !item.offline && fleet.needsSupported(item.host));
  const isOff = $derived(putOff(item, now.value));
  const canPutOff = $derived(mayPutOff && (isOff || until !== undefined));

  const title = $derived.by(() => {
    if (need) return need.title;
    if (item.kind === 'stopped') return item.agent?.refused ? `${agentName} was refused by its model` : `${agentName} stopped`;
    if (!p) return 'Question';
    if (p.method === 'secret') return `${p.name} is needed`;
    if (p.method === 'form') return formSummary(p.html);
    if (p.method !== 'ask') return p.title;
    return p.questions.length === 1 ? p.questions[0].question : `${p.questions.length} questions`;
  });
  const reason = $derived.by(() => {
    if (need) return [need.urgent, need.reason].filter(Boolean).join(' ');
    if (item.kind === 'stopped' && item.agent?.refused && !item.offline) return undefined;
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
  const conflict = $derived(need && conflictLine(need));
  /** Nobody looks after it: ask the user whether it still matters. */
  const stale = $derived(!!need && !need.urgent && now.value - need.updatedAt > STALE_MS && !(need.projectId && !need.projectHost && fleet.coordinator(item.host, need.projectId)?.enabled));

  // ─── What it takes ─────────────────────────────────────────────────────────────────────────
  const FEW = 3;
  let allSteps = $state(false);
  const steps = $derived(need?.steps ?? []);
  const shownSteps = $derived(allSteps || steps.length <= FEW ? steps : steps.slice(0, FEW - 1));
  const pictures = $derived(need && !item.offline ? (need.pictures ?? []).map((f, i) => ({ key: loadNeedPicture(item.host, need.id, f.name), name: f.caption ?? `Picture ${i + 1}`, html: f.mime === 'text/html' })) : []);
  const cardHost = $derived(need?.projectHost ?? item.host);
  const hasCard = $derived(!!need?.cardId && !!need.projectId && !item.offline && !!fleet.host(cardHost)?.online);
  let cardOpen = $state(false);
  const hasWay = $derived(!!need && (!!need.link || !!need.pr || hasCard));
  /** The pull request is a link of its own; agents tend to give it twice. */
  const link = $derived(need?.link === need?.pr ? undefined : need?.link);

  // ─── Asking back about a to-do ─────────────────────────────────────────────────────────────
  const canAsk = $derived(need?.kind === 'todo' && !!fleet.needsAsks[item.host]);
  const asked = $derived(need?.asked);
  let writing = $state(false);
  let words = $state('');
  const ASKED = { doIt: 'to do it', how: 'how to do it' };
  const ask = (what: 'doIt' | 'how' | 'text') =>
    run('Could not ask', async () => {
      await fleet.askAboutNeed(need!, what, what === 'text' ? words.trim() : undefined);
      if (what === 'text') [writing, words] = [false, ''];
    });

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
    return run('Could not put it off', () => fleet.snooze(item, isOff ? undefined : laterUntil(need, Date.now())));
  };

  const menu = $derived.by<MenuItem[]>(() => {
    const items: MenuItem[] = [];
    if (item.agent) items.push({ label: 'Open chat', icon: MessageSquareText, run: () => router.go({ name: 'agent', host: item.host, id: item.agent!.id, ...(need ? { at: need.createdAt } : {}) }) });
    if (need?.link || need?.pr) items.push({ label: 'Copy link', icon: Copy, run: () => copy((need.link ?? need.pr)!) });
    if (item.offline) return items;
    if (urgent) items.push({ label: 'Not urgent', icon: BellOff, run: () => void run('Could not change it', () => fleet.touchNeed(need!, true)) });
    if (canPutOff) items.push({ label: isOff ? 'Back now' : `Later (${backLabel(until!, now.value)})`, icon: isOff ? RotateCcw : Clock, run: () => void later() });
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
  {#if canPutOff}<button class="btn ghost sm later" disabled={busy} title={isOff ? 'Back into the list' : `Put off until ${backLabel(until!, now.value)}`} onclick={later}>{isOff ? 'Back now' : `Later · ${backLabel(until!, now.value)}`}</button>
  {:else if mayPutOff}<span class="foot later">No time left to put it off</span>{/if}
{/snippet}

{#snippet outcome(n: Need)}
  {#if n.worked || n.otherwise || n.after}
    <dl class="then">
      {#if n.worked}<div><dt><Check size={13} />Worked if</dt><dd>{n.worked}</dd></div>{/if}
      {#if n.otherwise}<div><dt><X size={13} />If not</dt><dd>{n.otherwise}</dd></div>{/if}
      {#if n.after}<div><dt><ArrowRight size={13} />Then</dt><dd>{n.after}</dd></div>{/if}
    </dl>
  {/if}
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
  {#if need?.due}
    <p class="due" class:now={(dueDay(need) ?? '') <= dayOf(now.value)}><CalendarClock size={13} />{overdue(need, now.value) ? 'Was due' : 'Due'} {dueLabel(need, now.value)}</p>
  {/if}
  {#if isOff}<p class="off"><Clock size={13} />Put off until {backLabel(item.until!, now.value)}</p>{/if}
  {#if reason}<p class="reason">{reason}</p>{/if}
  {#if item.kind === 'stopped' && item.agent?.refused && !item.offline}
    {@const agent = item.agent}
    <RefusalBar
      {agent}
      onmodel={() => {
        ui.modelPicker = key(agent.hostId, agent.id);
        router.go({ name: 'agent', host: agent.hostId, id: agent.id });
      }}
    />
  {/if}
  <Pictures {pictures} />
  {#if conflict}<p class="conflict"><GitMerge size={13} />{conflict}</p>{/if}
  {#if hasWay}
    <div class="ways">
      {#if link}
        <a class="btn way" class:primary={need?.kind === 'todo'} href={link} target="_blank" rel="noopener noreferrer" title={link}>
          <ExternalLink size={14} /><span>Open {need?.linkLabel ?? linkHost(link)}{#if need?.linkLabel}<small>{linkHost(link)}</small>{/if}</span>
        </a>
      {/if}
      {#if need?.pr}<a class="btn way" class:primary={need.kind === 'todo' && !link} href={need.pr} target="_blank" rel="noopener noreferrer" title={need.pr}><ExternalLink size={14} /><span>Open {prNumber(need.pr)}<small>{linkHost(need.pr)}</small></span></a>{/if}
      {#if hasCard}<button class="btn way" class:primary={need?.kind === 'todo' && !link && !need.pr} onclick={() => (cardOpen = true)}><NotebookPen size={14} /><span>Open card</span></button>{/if}
    </div>
  {/if}
  {#if steps.length}
    <ol class="steps">
      {#each shownSteps as s, i (i)}
        <li>
          <span class="n num">{i + 1}</span>
          <div class="step">
            <span>{s.text}</span>
            {#if s.link}<a class="go" href={s.link} target="_blank" rel="noopener noreferrer" title={s.link}><ExternalLink size={12} /><span>Open {s.linkLabel ?? linkHost(s.link)}{#if s.linkLabel}<small>{linkHost(s.link)}</small>{/if}</span></a>{/if}
            {#if s.copy}<button class="copy" title="Copy" aria-label="Copy {s.copy}" onclick={() => copy(s.copy!)}><span class="mono">{s.copy}</span><Copy size={13} /></button>{/if}
          </div>
        </li>
      {/each}
    </ol>
    {#if steps.length > FEW}
      <button class="more" aria-expanded={allSteps} onclick={() => (allSteps = !allSteps)}>{allSteps ? 'Show fewer steps' : `Show all ${steps.length} steps`}</button>
    {/if}
  {/if}
  {#if need?.kind === 'todo'}{@render outcome(need)}{/if}
  {#if need?.solved}<p class="solved"><Check size={13} />{agentName} reports it as solved{need.solved.note ? `: ${need.solved.note}` : ''}</p>{/if}
  {#if item.kind === 'question'}
    <a class="waits" href={agentHref}><Clock size={13} /><span>Agent “{agentName}” is waiting</span></a>
  {/if}

  {#if item.offline}
    <p class="foot">{fleet.host(item.host)?.name ?? 'Its host'} is offline.</p>
  {:else if stale}
    <div class="acts">
      <span class="still">Still relevant?</span>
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
          <span class="ol">{o}{#if need.effects?.[i]}<small>{need.effects[i]}</small>{/if}</span>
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
    {@render outcome(need)}
    <div class="acts">
      <button class="btn primary sm" disabled={busy || !answer} onclick={send}>{answer && answer.length <= 40 ? `Send “${answer}”` : 'Send answer'}</button>
      {@render laterButton()}
    </div>
  {:else if need}
    <div class="acts">
      <button class="btn sm wide" class:primary={urgent && !hasWay} disabled={busy} onclick={close}>Done</button>
      {@render laterButton()}
    </div>
  {:else}
    <div class="acts">
      <a class="btn sm wide" href={agentHref}>Open chat</a>
      {@render laterButton()}
    </div>
  {/if}

  {#if need?.kind === 'todo' && !item.offline && open}
    <div class="ask">
      {#if asked}
        <p class="asked">
          <span class="faint">{asked.what === 'text' ? `You wrote to ${asked.to.title}: “${asked.text}”` : `You asked ${asked.to.title} ${ASKED[asked.what]}`} · {ago(asked.at, now.value)}</span>
          {#if asked.reply}<span class="reply"><Check size={13} />{asked.reply.note ?? 'The entry is up to date.'}</span>{:else}<span class="faint">The answer will be here.</span>{/if}
        </p>
      {/if}
      {#if writing}
        <!-- svelte-ignore a11y_autofocus -->
        <textarea class="textarea" rows="3" placeholder="Message to {receiver}" bind:value={words} autofocus maxlength="4000"></textarea>
        <div class="acts">
          <button class="btn sm" disabled={busy || !words.trim()} onclick={() => ask('text')}>Send</button>
          <button class="btn ghost sm" onclick={() => (writing = false)}>Cancel</button>
        </div>
      {:else}
        <div class="acts">
          {#if canAsk && receiver}
            {#if !asked}<span class="foot">Ask {receiver}</span>{/if}
            {#if !asked || asked.reply}
              <button class="btn ghost sm" disabled={busy} title="Ask {receiver} to do it. Approvals and secrets keep their own dialogs." onclick={() => ask('doIt')}>Do it for me</button>
              <button class="btn ghost sm" disabled={busy} title="Ask {receiver} how it is done" onclick={() => ask('how')}>How?</button>
            {/if}
            <button class="btn ghost sm" onclick={() => (writing = true)}>Write…</button>
          {/if}
          {#if agentHref}<a class="btn ghost sm" href={agentHref}>Open chat</a>{/if}
          {#if canAsk && !receiver}<span class="foot">The agent that added this is gone: there is nobody to ask.</span>{/if}
        </div>
      {/if}
    </div>
  {/if}
  {#if !item.offline && open && need?.kind === 'decision' && receiver}<p class="foot">Your answer goes to {receiver}.</p>{/if}
</article>

{#if cardOpen && need?.cardId && need.projectId}
  <NeedCardView host={cardHost} projectId={need.projectId} cardId={need.cardId} onclose={() => (cardOpen = false)} />
{/if}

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
  .due,
  .off,
  .conflict,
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
  .due,
  .off,
  .conflict {
    color: var(--text-2);
  }
  .due.now {
    color: var(--amber);
    font-weight: 500;
  }
  .due > :global(svg),
  .off > :global(svg),
  .conflict > :global(svg),
  .waits > :global(svg),
  .solved > :global(svg) {
    flex: none;
    align-self: center;
  }
  .steps {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .steps li {
    display: flex;
    gap: 9px;
    min-width: 0;
  }
  .n {
    display: grid;
    place-items: center;
    flex: none;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    background: var(--bg-3);
    color: var(--text-2);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  .step {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: flex-start;
    gap: 5px;
    min-width: 0;
  }
  .go {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--accent-text);
    font-size: var(--fs-sm);
  }
  .go:hover {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .go > :global(svg),
  .copy > :global(svg) {
    flex: none;
  }
  .copy {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 100%;
    padding: 5px 9px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  .copy:hover {
    border-color: var(--text-3);
  }
  .copy .mono {
    display: -webkit-box;
    overflow: hidden;
    font-size: var(--fs-sm);
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  .more {
    align-self: flex-start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-text);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .more:hover {
    text-decoration: underline;
  }
  .ways {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  /* The whole host is shown: cut off, it could pass for another one. */
  .way {
    height: auto;
    min-height: 30px;
    max-width: 100%;
    padding: 4px 12px;
    text-align: left;
    white-space: normal;
  }
  .way small,
  .go small,
  .ol small {
    display: block;
    font-size: var(--fs-xs);
    font-weight: 400;
  }
  .go small {
    color: var(--text-3);
  }
  .way small {
    opacity: 0.85;
  }
  .ol small {
    margin-top: 2px;
    color: var(--text-2);
  }
  .then {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin: 0;
    font-size: var(--fs-sm);
  }
  .then div {
    display: flex;
    gap: 8px;
  }
  .then dt {
    display: flex;
    align-items: center;
    gap: 5px;
    flex: none;
    align-self: flex-start;
    width: 84px;
    color: var(--text-3);
  }
  .then dd {
    min-width: 0;
    margin: 0;
    color: var(--text-2);
  }
  .ask {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 6px;
    border-top: 1px solid var(--border);
  }
  .ask .acts {
    margin-top: 0;
    padding-top: 0;
  }
  .asked {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: var(--fs-sm);
  }
  .reply {
    color: var(--green);
  }
  .reply > :global(svg) {
    margin-right: 5px;
    vertical-align: -2px;
  }
  .textarea {
    height: auto;
    padding: 7px 9px;
    resize: vertical;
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
    flex-wrap: wrap;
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
  .still {
    margin-right: auto;
    color: var(--amber);
    font-weight: 500;
  }
  .later {
    margin-left: auto;
  }
  .foot {
    color: var(--text-3);
    font-size: var(--fs-xs);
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
      flex: 1 1 auto;
    }
    .way {
      flex: 1 1 auto;
      justify-content: center;
      min-height: 44px;
      font-size: var(--fs);
    }
    .go,
    .more {
      min-height: 32px;
    }
    .copy {
      min-height: 44px;
    }
    .foot.later {
      height: auto;
      padding: 0;
      font-size: var(--fs-xs);
    }
    /* Quieter than what settles the entry. */
    .ask .foot {
      flex: 1 0 100%;
    }
    .ask .acts .btn.ghost {
      padding: 0 10px;
    }
  }
</style>
