<script lang="ts">
  import type { Component } from 'svelte';
  import { seconds } from '../lib/clock.svelte';
  import { clock, duration } from '../lib/format';
  import type { Subagent, TimelineItem } from '../lib/protocol';
  import { Check, ChevronRight, Clock, FileText, Globe, Image, Pencil, Search, Terminal, Users, Wrench, X, Link, ListTodo, MessageSquareText } from '../lib/icons';
  import WaitText from '../components/WaitText.svelte';
  import SubagentList from './SubagentList.svelte';
  import WaitTargets from './WaitTargets.svelte';

  // `onimage`: opens one of the call's result images (screenshots, viewed files) in the side panel.
  // `onsubagent`: opens one of the subagents the call started.
  // `host`: the agent's, to name the agents it waits for.
  let { item, host, onsubagent, onimage }: { item: TimelineItem; host?: string; onsubagent?: (item: TimelineItem, s: Subagent) => void; onimage?: (name: string) => void } = $props();
  let open = $state(false);

  const ICONS: Record<string, Component<{ size?: number }>> = {
    read: FileText,
    write: Pencil,
    edit: Pencil,
    ast_edit: Pencil,
    bash: Terminal,
    eval: Terminal,
    grep: Search,
    glob: Search,
    find: Search,
    ast_grep: Search,
    browser: Globe,
    web_search: Globe,
    fetch: Link,
    task: Users,
    todo_write: ListTodo,
    ask: MessageSquareText,
    wait: Clock,
    coocoo_wait: Clock,
  };

  const tool = $derived(item.tool!);
  const Icon = $derived(ICONS[tool.name] ?? Wrench);

  const running = $derived(tool.status === 'running');
  // Older daemons leave the reason in the intent.
  const wait = $derived(tool.wait && { ...tool.wait, reason: tool.wait.reason ?? tool.intent });
  /** The whole wait, counted from the first of several calls in a row for the same thing. */
  const waited = $derived(wait && !running ? Math.max(0, item.ts + (tool.durationMs ?? 0) - wait.since) : undefined);

  /** Pretty-printed args, falling back to the raw (possibly truncated) JSON. */
  const args = $derived.by(() => {
    if (!open) return '';
    try {
      return JSON.stringify(JSON.parse(tool.args), null, 2);
    } catch {
      return tool.args;
    }
  });

  /** One-line summary when the tool carries no intent: the most telling argument. */
  const summary = $derived.by(() => {
    if (tool.intent) return tool.intent;
    try {
      const a = JSON.parse(tool.args);
      return String(a.path ?? a.command ?? a.pattern ?? a.url ?? a.query ?? a.description ?? a.reason ?? '');
    } catch {
      return '';
    }
  });
</script>

<div class="tool" data-status={tool.status} class:open>
  <button class="row" onclick={() => (open = !open)} aria-expanded={open}>
    <span class="ic"><Icon size={13} /></span>
    {#if wait}
      <span class="waiting"><WaitText {wait} {host} total={waited} /></span>
    {:else}
      <span class="name mono">{tool.name}</span>
      <span class="intent ellipsis">{summary}</span>
      <span class="dur num">{running ? clock(seconds.value - item.ts) : duration(tool.durationMs)}</span>
    {/if}
    <span class="st">
      {#if tool.status === 'running'}<span class="spinner"></span>{:else if tool.status === 'ok'}<Check size={13} />{:else}<X size={13} />{/if}
    </span>
    <span class="chev"><ChevronRight size={12} /></span>
  </button>
  {#if wait && running}<WaitTargets {wait} {host} />{/if}
  {#if onimage && item.images?.length}
    {@const n = item.images.length}
    <button class="shots" onclick={() => onimage(item.images![0].name)} title="Show in the Images tab">
      <Image size={12} />{n === 1 ? '1 image' : `${n} images`}
    </button>
  {/if}
  {#if open}
    <div class="detail">
      {#if wait?.targets?.length}
        <div class="lbl">{running ? 'Waiting for' : 'Waited for'}</div>
        {#each wait.targets as t (`${t.kind}:${t.host ?? ''}:${t.id}`)}<pre class="mono">{t.command ?? t.label}</pre>{/each}
      {/if}
      {#if !wait || args !== '{}'}
        <div class="lbl">Arguments</div>
        <pre class="mono">{args}</pre>
      {/if}
      {#if tool.output}
        <div class="lbl">Output</div>
        <pre class="mono out">{tool.output}</pre>
      {/if}
    </div>
  {/if}
  {#if tool.subagents?.length}<SubagentList subagents={tool.subagents} onsubagent={onsubagent && ((s) => onsubagent(item, s))} />{/if}
</div>

<style>
  .tool + :global(.tool) {
    border-top: 1px solid var(--border);
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    height: 32px;
    padding: 0 10px;
    border: 0;
    background: transparent;
    color: var(--text-2);
    text-align: left;
    cursor: pointer;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .ic {
    display: flex;
    color: var(--text-3);
    flex: none;
  }
  .name {
    flex: none;
    color: var(--text);
    font-size: 11.5px;
    font-weight: 500;
  }
  .intent {
    flex: 1;
    font-size: var(--fs-sm);
  }
  .waiting {
    flex: 1;
    min-width: 0;
    font-size: var(--fs-sm);
  }
  .dur {
    flex: none;
    color: var(--text-3);
    font-size: var(--fs-xs);
  }
  .st {
    display: grid;
    place-items: center;
    width: 14px;
    flex: none;
    color: var(--green);
  }
  .st .spinner {
    width: 11px;
    height: 11px;
    border-top-color: var(--blue);
  }
  [data-status='error'] .st,
  [data-status='error'] .name {
    color: var(--red);
  }
  .chev {
    display: flex;
    flex: none;
    color: var(--text-3);
    transition: transform var(--t-fast) var(--ease);
  }
  .open .chev {
    transform: rotate(90deg);
  }
  .shots {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin: -4px 0 6px 31px;
    padding: 1px 6px;
    border: 1px solid var(--border);
    border-radius: 99px;
    background: var(--bg);
    color: var(--text-2);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .shots:hover {
    border-color: var(--border-strong);
    color: var(--text);
  }
  .detail {
    padding: 2px 10px 10px 31px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .lbl {
    margin-top: 4px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    font-weight: 600;
  }
  pre {
    margin: 0;
    max-height: 320px;
    overflow: auto;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--code-bg);
    font-size: 11.5px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  [data-status='error'] .out {
    color: var(--del-text);
  }
</style>
