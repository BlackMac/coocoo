<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import type { FeedProject, FeedRule } from '../lib/protocol';
  import Dialog from '../components/Dialog.svelte';
  import ProjectMark from './ProjectMark.svelte';

  // From when on finished work of each project appears. Saved at once, per project.
  const RULES: { id: FeedRule; label: string }[] = [
    { id: 'merged', label: 'When merged' },
    { id: 'released', label: 'When released' },
    { id: 'live', label: 'When live' },
    { id: 'done', label: 'When its agent says so' },
  ];
  let rows = $state<(FeedProject & { host: string })[]>([]);
  const nameOf = (r: { host: string; projectId: string }) => fleet.project(r.host, r.projectId)?.name ?? r.projectId;
  const sorted = $derived([...rows].sort((a, b) => nameOf(a).localeCompare(nameOf(b))));
  let loading = $state(true);
  /** Hosts that did not answer, and why. */
  let failed = $state<string[]>([]);

  $effect(() => {
    // Once: what it reads may change while it is open.
    const hosts = untrack(() => fleet.hostList.filter((h) => h.online && fleet.feedNew[h.id] !== undefined));
    const ask = async (host: string, name: string) => {
      try {
        const projects = await fleet.call('feed.projects', undefined, host);
        rows.push(...projects.map((p) => ({ ...p, host })));
      } catch (err) {
        failed.push(`${name}: ${err instanceof Error ? err.message : err}`);
      }
    };
    void Promise.all(hosts.map((h) => ask(h.id, h.name))).then(() => (loading = false));
  });

  async function set(row: FeedProject & { host: string }, rule: FeedRule) {
    const before = row.rule;
    row.rule = rule;
    try {
      Object.assign(row, await fleet.call('feed.setRule', { projectId: row.projectId, rule }, row.host));
    } catch (err) {
      row.rule = before;
      ui.error('Not saved', err);
    }
  }
</script>

<Dialog title="When posts appear" width={560} onclose={() => (ui.dialog = null)}>
  <p>A post appears once you can use what it tells about. Until then it waits.</p>
  {#each failed as text (text)}<p role="alert">{text}</p>{/each}
  {#if loading}<span class="spinner"></span>{/if}
  <ul>
    {#each sorted as row (key(row.host, row.projectId))}
      {@const p = fleet.project(row.host, row.projectId)}
      <li>
        <ProjectMark project={p} size={20} />
        <label for="rule-{row.host}-{row.projectId}">
          <b>{nameOf(row)}</b> <span class="faint">{fleet.host(row.host)?.name}</span>
          <span class="hint">{row.rule === row.suggested ? row.why : `Coocoo suggests: ${RULES.find((r) => r.id === row.suggested)?.label.toLowerCase()}. ${row.why}`}</span>
        </label>
        <select id="rule-{row.host}-{row.projectId}" class="input" value={row.rule} onchange={(e) => set(row, e.currentTarget.value as FeedRule)}>
          {#each RULES as r (r.id)}<option value={r.id}>{r.label}</option>{/each}
        </select>
      </li>
    {/each}
  </ul>
</Dialog>

<style>
  p {
    margin: 0 0 8px;
    color: var(--text-2);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 0;
    border-top: 1px solid var(--border);
  }
  label {
    flex: 1;
    min-width: 0;
  }
  .hint {
    display: block;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  select {
    flex: none;
    width: 172px;
  }
  @media (max-width: 640px) {
    li {
      flex-wrap: wrap;
    }
    select {
      width: 100%;
    }
  }
</style>
