<script lang="ts">
  import { untrack } from 'svelte';
  import type { Subagent, TimelineItem } from '../lib/protocol';
  import { mergeErrors, parseError, type ProviderError } from '../lib/providerError';
  import { key } from '../lib/fleet.svelte';
  import { folds } from '../lib/quiet';
  import { ui } from '../lib/ui.svelte';
  import AgentMessage from './AgentMessage.svelte';
  import UserItem from './UserItem.svelte';
  import AssistantItem from './AssistantItem.svelte';
  import ThinkingItem from './ThinkingItem.svelte';
  import ToolItem from './ToolItem.svelte';
  import RefinementItem from './RefinementItem.svelte';
  import NeedItem from './NeedItem.svelte';
  import ErrorItem from './ErrorItem.svelte';
  import QuietFold from './QuietFold.svelte';

  // Timeline items as rendered in a transcript (an agent's, or a subagent's). Renders no wrapper
  // element, so the parent's layout applies to each block. `host`/`projectId`: the agent's project,
  // whose board shows card refinements (`kanban_refine`) below the call; so are entries of “Needs you”. `host`/`agentId`: the
  // agent whose user message images are shown and whose tool result images open in its Images
  // tab. `highlight`: an item id whose block is wrapped in a briefly flashing `.at` element (a
  // moment jumped to via `?at=`). `erroractions`: offered on the last block when it is a rate
  // limit or quota error (the agent's turn just failed on it). `reading`: the user looks at something
  // further up, so what turns out to be quiet now does not fold under their eyes. `onunfold`: they
  // opened a fold.
  let {
    items,
    onsubagent,
    host,
    agentId,
    projectId,
    highlight,
    erroractions,
    freshUndo,
    onkeepcontext,
    reading = false,
    onunfold,
  }: {
    items: TimelineItem[];
    onsubagent?: (item: TimelineItem, s: Subagent) => void;
    host?: string;
    agentId?: string;
    projectId?: string;
    highlight?: string;
    erroractions?: { model: () => void; retry: () => void };
    /** `seq` of the `contextCut` item whose fresh start can still be taken back. */
    freshUndo?: number;
    onkeepcontext?: () => void;
    reading?: boolean;
    onunfold?: () => void;
  } = $props();
  /** `contextCut` items whose handoff note is unfolded. */
  let notes = $state<Record<string, boolean>>({});
  const isRefinement = (it: TimelineItem) => it.tool?.name === 'kanban_refine' && it.tool.status === 'ok';
  const isNeed = (it: TimelineItem) => it.tool?.name === 'coocoo_needs_you' && it.tool.status === 'ok';
  const onimage = $derived(host && agentId ? (name: string) => ui.showImages(key(host, agentId), name, { agentId, projectId }) : undefined);

  /** Groups consecutive tool calls so they render as one compact block, and consecutive errors
   *  with the same cause (a failed request and its exhausted retries) into one error. */
  type Block =
    | { kind: 'tools'; items: TimelineItem[]; id: string }
    | { kind: 'error'; items: TimelineItem[]; errors: ProviderError[]; id: string }
    | { kind: 'item'; item: TimelineItem; id: string };
  type FoldBlock = { kind: 'fold'; blocks: Block[]; marks: TimelineItem[]; reports: number; since: number; id: string };
  function grouped(items: TimelineItem[]): Block[] {
    const out: Block[] = [];
    for (const it of items) {
      const last = out.at(-1);
      if (it.kind === 'tool') {
        if (last?.kind === 'tools') last.items.push(it);
        else out.push({ kind: 'tools', items: [it], id: `t:${it.id}` });
      } else if (it.kind === 'error') {
        const error = parseError(it.text ?? '');
        if (last?.kind === 'error' && last.errors[0].key === error.key) {
          last.items.push(it);
          last.errors.push(error);
        } else out.push({ kind: 'error', items: [it], errors: [error], id: `e:${it.id}` });
      } else out.push({ kind: 'item', item: it, id: it.id });
    }
    return out;
  }

  /** Answers whose stretch became quiet while the user was reading. */
  let kept = $state<Record<string, boolean>>({});
  let newest: number | undefined;
  $effect.pre(() => {
    const mark = items.filter((it) => it.quiet).at(-1);
    const before = newest;
    if (items.length) newest = mark?.seq ?? 0;
    if (mark && before !== undefined && mark.seq > before && untrack(() => reading)) kept[mark.id] = true;
  });

  const blocks = $derived.by<(Block | FoldBlock)[]>(() => {
    if (!ui.foldReports) return grouped(items);
    const out: (Block | FoldBlock)[] = [];
    let at = 0;
    for (const f of folds(items, kept)) {
      out.push(...grouped(items.slice(at, f.start)));
      out.push({ kind: 'fold', blocks: grouped(items.slice(f.start, f.end + 1)), marks: f.marks, reports: f.reports, since: f.since, id: `q:${f.marks[0].id}` });
      at = f.end + 1;
    }
    return at ? out.concat(grouped(items.slice(at))) : grouped(items);
  });
  /** Folds the user opened, by the answers in them: more may join a fold, before and after. */
  let opened = $state<Record<string, boolean>>({});
  const isOpen = (b: FoldBlock) => b.marks.some((m) => opened[m.id]);
  function toggle(b: FoldBlock, open: boolean) {
    if (open) onunfold?.();
    for (const m of b.marks) opened[m.id] = open;
  }
  /** Messages of other agents (`<item id>/<index>`) the user opened or closed. */
  let messages = $state<Record<string, boolean>>({});
  function toggleMessage(id: string, open: boolean) {
    if (open) onunfold?.();
    messages[id] = open;
  }
  // A link into a fold opens it for good.
  $effect.pre(() => {
    const id = highlight;
    if (!id) return;
    const b = untrack(() => blocks.find((b) => b.kind === 'fold' && b.blocks.some((c) => inBlock(c, id))));
    if (b?.kind === 'fold') for (const m of b.marks) opened[m.id] = true;
    const from = untrack(() => items.find((it) => it.id === id)?.from);
    from?.forEach((_, i) => (messages[`${id}/${i}`] = true));
  });
  const lastId = $derived(blocks.at(-1)?.id);
  const inBlock = (b: Block, id: string) => (b.kind === 'item' ? b.item.id === id : b.items.some((it) => it.id === id));
</script>

{#snippet block(b: Block)}
  {#if b.kind === 'tools'}
    <div class="tools">
      {#each b.items as it (it.id)}<ToolItem item={it} {host} {onsubagent} {onimage} />{/each}
    </div>
    {#if host}
      {#each b.items.filter(isNeed) as it (it.id)}<NeedItem item={it} {host} />{/each}
    {/if}
    {#if host && projectId}
      {#each b.items.filter(isRefinement) as it (it.id)}<RefinementItem item={it} {host} {projectId} />{/each}
    {/if}
  {:else if b.kind === 'error'}
    <ErrorItem error={mergeErrors(b.errors)} actions={b.id === lastId ? erroractions : undefined} />
  {:else if b.item.from?.length}
    {@const item = b.item}
    {#each item.from ?? [] as from, i (i)}
      {@const id = `${item.id}/${i}`}
      <AgentMessage {from} {id} ts={item.ts} open={messages[id]} unfolded={!ui.foldReports} ontoggle={(open) => toggleMessage(id, open)} />
    {/each}
  {:else if b.item.kind === 'user'}
    <UserItem item={b.item} {host} {agentId} />
  {:else if b.item.kind === 'assistant'}
    <AssistantItem item={b.item} />
  {:else if b.item.kind === 'thinking'}
    <ThinkingItem item={b.item} />
  {:else if b.item.kind === 'notice'}
    <div class="notice"><span>{b.item.text}</span></div>
  {:else if b.item.kind === 'contextCut'}
    {@const item = b.item}
    <div class="cut">
      <div class="notice">
        <span>New task, fresh context</span>
        {#if item.text}
          <button class="btn ghost sm" aria-expanded={!!notes[item.id]} onclick={() => (notes[item.id] = !notes[item.id])}>{notes[item.id] ? 'Hide handoff' : 'Show handoff'}</button>
        {/if}
        {#if onkeepcontext && freshUndo === item.seq}
          <button class="btn sm" onclick={onkeepcontext} title="Sets the fresh session aside and sends your message to the earlier conversation instead">Continue with full context</button>
        {/if}
      </div>
      {#if notes[item.id]}<pre class="command mono note">{item.text}</pre>{/if}
    </div>
  {:else}
    <pre class="command mono">{b.item.text}</pre>
  {/if}
{/snippet}

{#snippet flashing(b: Block)}
  {#if highlight && inBlock(b, highlight)}
    <div class="at">{@render block(b)}</div>
  {:else}
    {@render block(b)}
  {/if}
{/snippet}

{#each blocks as b (b.id)}
  {#if b.kind === 'fold'}
    <QuietFold reports={b.reports} since={b.since} last={b.marks.at(-1)!} open={isOpen(b)} ontoggle={(open) => toggle(b, open)}>
      {#each b.blocks as c (c.id)}{@render flashing(c)}{/each}
    </QuietFold>
  {:else}
    {@render flashing(b)}
  {/if}
{/each}

<style>
  .at {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin: -6px;
    padding: 6px;
    border-radius: var(--r-lg);
    animation: at-flash 2.4s ease-out;
  }
  @keyframes at-flash {
    0%,
    35% {
      background: var(--accent-soft);
      box-shadow: 0 0 0 1px var(--accent);
    }
    100% {
      background: transparent;
      box-shadow: 0 0 0 1px transparent;
    }
  }
  .tools {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--bg-1);
    overflow: hidden;
  }
  .notice {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .notice::before,
  .notice::after {
    content: '';
    flex: 1;
    border-top: 1px solid var(--border);
  }
  .cut {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .cut .notice {
    flex-wrap: wrap;
    color: var(--text-2);
  }
  .cut .btn {
    flex: none;
    height: 22px;
    font-size: var(--fs-xs);
  }
  .cut .note {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .command {
    margin: 0;
    max-height: 420px;
    overflow: auto;
    padding: 9px 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--code-bg);
    color: var(--text-2);
    font-size: 11.5px;
    line-height: 1.5;
    white-space: pre;
  }
</style>
