<script lang="ts" module>
  /** Folder (path segments below the agent's directory) each agent's panel shows, kept while the panel is closed. */
  const places: Record<string, string[]> = {};
  let showHidden = $state(false);
</script>

<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, key } from '../lib/fleet.svelte';
  import { ui } from '../lib/ui.svelte';
  import { ago, bytes } from '../lib/format';
  import type { AgentSummary, FsEntry } from '../lib/protocol';
  import { files as count } from '../lib/attached';
  import { fileDrop } from '../lib/drop';
  import { fileIcon } from '../lib/fileKind';
  import { ArrowUp, Download, Eye, EyeOff, Folder, FolderGit2, RefreshCw, Upload, X } from '../lib/icons';
  import { CALL_TIMEOUT, CHUNK, lostConnection, pasted, pickedFiles, sizeOf, uploadFile, type Picked, type PickedFile } from '../lib/upload';
  import DropHint from '../components/DropHint.svelte';

  let { agent: a }: { agent: AgentSummary } = $props();

  interface Transfer {
    id: number;
    up: boolean;
    name: string;
    done: number;
    total: number;
    cancelled: boolean;
  }

  const k = $derived(key(a.hostId, a.id));
  let segs = $state<string[]>([]);
  let dir = $state<{ path: string; entries: FsEntry[] } | null>(null);
  let loading = $state(false);
  let error = $state('');
  /** The folder files are held over: one in the list, else the one shown. */
  let over = $state<{ path: string; name: string } | null>(null);
  let root = $state<HTMLElement>();
  let transfers = $state<Transfer[]>([]);
  let fileInput = $state<HTMLInputElement>();
  let seq = 0;

  const rootName = $derived(a.cwd.replace(/\/+$/, '').split('/').pop() || a.cwd);
  const dirPath = (s: string[]) => [a.cwd.replace(/\/+$/, ''), ...s].join('/');

  async function load() {
    const want = segs.slice();
    loading = true;
    try {
      const r = await fleet.call('fs.list', { path: dirPath(want), hidden: showHidden }, a.hostId);
      // A newer navigation may have finished first.
      if (want.join('/') !== segs.join('/')) return;
      dir = r;
      error = '';
    } catch (err) {
      if (want.join('/') !== segs.join('/')) return;
      // A folder that is gone: back to the nearest one above.
      if (want.length) {
        go(want.slice(0, -1));
        return;
      }
      dir = null;
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  function go(s: string[]) {
    segs = s;
    places[k] = s;
    void load();
  }

  // Another agent, or the hidden toggle: start where this agent's panel was.
  $effect(() => {
    void showHidden;
    const at = places[k] ?? [];
    untrack(() => {
      segs = at;
      dir = null;
      void load();
    });
  });

  // A turn may have created or removed files.
  let lastStatus: string | undefined;
  $effect(() => {
    const s = a.status;
    if (lastStatus !== undefined && s !== lastStatus && s === 'idle') untrack(load);
    lastStatus = s;
  });

  function open(e: FsEntry) {
    if (e.isDir) go([...segs, e.name]);
    else void download(e);
  }

  function addTransfer(up: boolean, name: string, total: number): Transfer {
    transfers.push({ id: ++seq, up, name, done: 0, total, cancelled: false });
    return transfers[transfers.length - 1];
  }
  function removeTransfer(t: Transfer) {
    transfers = transfers.filter((x) => x.id !== t.id);
  }

  function decode(b64: string): Uint8Array<ArrayBuffer> {
    const s = atob(b64);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
    return out;
  }

  async function download(e: FsEntry) {
    const t = addTransfer(false, e.name, e.size ?? 0);
    const parts: Uint8Array<ArrayBuffer>[] = [];
    try {
      let offset = 0;
      let size = -1;
      while (!t.cancelled) {
        const r = await fleet.call('fs.read', { path: e.path, offset, length: CHUNK }, a.hostId, CALL_TIMEOUT);
        if (size < 0) size = t.total = r.size;
        else if (r.size !== size) throw new Error('The file changed during the download.');
        const chunk = decode(r.data);
        parts.push(chunk);
        offset += chunk.length;
        t.done = offset;
        if (!chunk.length || offset >= size) break;
      }
      if (t.cancelled) return;
      const url = URL.createObjectURL(new Blob(parts));
      const link = document.createElement('a');
      link.href = url;
      link.download = e.name;
      link.click();
      // The download has started reading the blob by the time this runs.
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
      if (fleet.native) ui.toast('success', `Downloaded ${e.name}`, 'Saved in your Downloads folder.');
    } catch (err) {
      ui.error(`Could not download ${e.name}`, err);
    } finally {
      removeTransfer(t);
    }
  }

  /** What exists of `paths` below `folder`, and in which folders they go: whether it is a folder. */
  async function existing(folder: string, paths: string[]): Promise<Map<string, boolean>> {
    const there = new Map<string, boolean>();
    const list = async (sub: string) => {
      const r = await fleet.call('fs.list', { path: folder + (sub && `/${sub}`), hidden: true }, a.hostId);
      for (const e of r.entries) there.set(sub ? `${sub}/${e.name}` : e.name, e.isDir);
    };
    await list('');
    // Folders before those in them.
    const subs = new Set(paths.flatMap((p) => p.split('/').slice(0, -1).map((_, i, all) => all.slice(0, i + 1).join('/'))));
    for (const sub of [...subs].sort()) if (there.get(sub)) await list(sub);
    return there;
  }

  /** Uploads one file after another; one that fails does not stop the others. */
  async function upload(files: PickedFile[], folder: string, replace: Set<string>) {
    const host = a.hostId;
    const t = addTransfer(true, '', sizeOf(files));
    const failed: string[] = [];
    let before = 0;
    let n = 0;
    for (const [i, f] of files.entries()) {
      if (t.cancelled) break;
      t.name = files.length === 1 ? f.path : `${i + 1}/${files.length} ${f.path}`;
      try {
        const progress = (sent: number) => (t.done = before + sent);
        if (await uploadFile(host, `${folder}/${f.path}`, f.file, { root: folder, overwrite: replace.has(f.path), progress, cancelled: () => t.cancelled })) n++;
      } catch (err) {
        failed.push(`${f.path}: ${err instanceof Error ? err.message : err}`);
        if (lostConnection(err)) break;
      }
      before += f.file.size;
      t.done = before;
    }
    removeTransfer(t);
    if (failed.length) {
      const missing = files.length - n;
      ui.toast('error', missing === 1 ? 'A file was not uploaded' : `${count(missing)} were not uploaded`, failed.slice(0, 3).join('\n'));
    }
    if (n) ui.toast('success', files.length === 1 ? `Uploaded ${files[0].path}` : `Uploaded ${count(n)}`);
    void load();
  }

  /** Uploads into `folder`; asks once before it uploads whole folders or replaces files. */
  async function take(from: Picked | Promise<Picked>, folder: string | undefined) {
    if (!folder) return;
    const { files: single, folders, problems } = await from;
    if (problems.length) ui.toast('error', 'Not everything is uploaded', problems.join(' '));
    const files = [...single, ...folders.flatMap((d) => d.files.map((f) => ({ path: `${d.name}/${f.path}`, file: f.file })))];
    if (!files.length) return;
    let there: Map<string, boolean>;
    try {
      there = await existing(folder, files.map((f) => f.path));
    } catch (err) {
      return ui.error('Could not upload', err);
    }
    const parents = new Set(files.flatMap((f) => f.path.split('/').slice(0, -1).map((_, i, all) => all.slice(0, i + 1).join('/'))));
    const mixed = [...files.map((f) => f.path).filter((p) => there.get(p)), ...[...parents].filter((p) => there.get(p) === false)];
    if (mixed.length) return ui.toast('error', 'Nothing was uploaded', `A file and a folder have the same name: ${mixed.slice(0, 5).join(', ')}`);
    const clash = files.map((f) => f.path).filter((p) => there.has(p));
    const run = () => upload(files, folder, new Set(clash));
    if (!clash.length && !folders.length) return run();
    const names = clash.length > 5 ? `${clash.slice(0, 5).join(', ')} and ${clash.length - 5} more` : clash.join(', ');
    const replace = clash.length ? `${names} ${clash.length === 1 ? 'exists' : 'exist'} in ${folder}. Replace ${clash.length === 1 ? 'it' : 'them'}?` : '';
    ui.dialog = {
      kind: 'confirm',
      title: folders.length === 1 ? `Upload the folder “${folders[0].name}”?` : folders.length ? `Upload ${folders.length} folders?` : clash.length === 1 ? 'Replace file?' : `Replace ${clash.length} files?`,
      message: [folders.length ? `${count(files.length)}, ${bytes(sizeOf(files))}, to ${folder}.` : '', replace].filter(Boolean).join(' '),
      action: folders.length ? (clash.length ? 'Upload and replace' : 'Upload') : 'Replace',
      danger: clash.length > 0,
      // The dialog need not stay open for it.
      run: () => void run(),
    };
  }

  /** The folder in the list that `target` belongs to, else the one shown. */
  function folderAt(target: Element) {
    const row = target.closest<HTMLElement>('[data-folder]');
    return row ? { path: row.dataset.folder!, name: row.dataset.name! } : dir ? { path: dir.path, name: segs.at(-1) ?? rootName } : null;
  }

  // Pasted while the panel has the focus (a click in it is enough), not in one of its fields.
  function onpaste(e: ClipboardEvent) {
    if (e.defaultPrevented || !dir || !root?.contains(document.activeElement)) return;
    const files = pasted(e);
    if (files) void take(files, dir.path);
  }
</script>

<svelte:window {onpaste} />

<div
  class="files"
  tabindex="-1"
  bind:this={root}
  {@attach fileDrop({
    over: (at) => {
      const to = at && folderAt(at);
      if (to?.path !== over?.path) over = to;
    },
    drop: (files, at) => void take(files, folderAt(at)?.path),
  })}
>
  <div class="toolbar">
    <nav class="crumbs" aria-label="Folder">
      <button class="crumb" title={a.cwd} onclick={() => go([])}>{rootName}</button>
      {#each segs as s, i (i)}
        <span class="sep">/</span>
        <button class="crumb" onclick={() => go(segs.slice(0, i + 1))}>{s}</button>
      {/each}
    </nav>
    <button
      class="btn ghost icon sm"
      class:active={showHidden}
      title={showHidden ? 'Hide dot files' : 'Show dot files'}
      aria-label={showHidden ? 'Hide dot files' : 'Show dot files'}
      onclick={() => (showHidden = !showHidden)}
    >
      {#if showHidden}<Eye size={13} />{:else}<EyeOff size={13} />{/if}
    </button>
    <button class="btn ghost icon sm" title="Refresh" aria-label="Refresh" onclick={load} disabled={loading}>
      <span class:spin={loading}><RefreshCw size={13} /></span>
    </button>
    <button class="btn sm" title="Upload files of any type into this folder (or drop or paste them here)" onclick={() => fileInput?.click()} disabled={!dir}>
      <Upload size={13} /> Upload
    </button>
    <input
      type="file"
      multiple
      hidden
      bind:this={fileInput}
      onchange={(e) => {
        void take(pickedFiles(e.currentTarget.files), dir?.path);
        e.currentTarget.value = '';
      }}
    />
  </div>

  {#if error}
    <div class="empty"><strong>Could not list the folder</strong><span>{error}</span></div>
  {:else if dir}
    <div class="list">
      {#if segs.length}
        <button class="row" onclick={() => go(segs.slice(0, -1))} title="Up one folder">
          <span class="ic"><ArrowUp size={14} /></span><span class="name">..</span>
        </button>
      {/if}
      {#each dir.entries as e (e.name)}
        {@const Icon = e.isGit ? FolderGit2 : e.isDir ? Folder : fileIcon(e.name)}
        <div class="row" class:hidden={e.name.startsWith('.')} class:into={e.isDir && over?.path === e.path} data-folder={e.isDir ? e.path : undefined} data-name={e.name}>
          <button class="main" onclick={() => open(e)} title={e.isDir ? `Open ${e.name}` : `Download ${e.name}`}>
            <span class="ic" class:dir={e.isDir}>
              <Icon size={14} />
            </span>
            <span class="name ellipsis">{e.name}</span>
            {#if e.size != null}<span class="size num">{bytes(e.size)}</span>{/if}
            {#if e.modified}<span class="when num" title={new Date(e.modified).toLocaleString()}>{ago(e.modified)}</span>{/if}
          </button>
          {#if !e.isDir}
            <button class="btn ghost icon sm dl" title="Download" aria-label="Download {e.name}" onclick={() => download(e)}><Download size={13} /></button>
          {/if}
        </div>
      {:else}
        <div class="empty"><span>Empty folder. Drop files here to upload them.</span></div>
      {/each}
    </div>
    {#if over}<DropHint>Drop to upload into “{over.name}”</DropHint>{/if}
  {:else}
    <div class="empty"><span class="spinner"></span></div>
  {/if}

  {#if transfers.length}
    <div class="transfers">
      {#each transfers as t (t.id)}
        <div class="transfer">
          {#if t.up}<Upload size={12} />{:else}<Download size={12} />{/if}
          <span class="tname ellipsis">{t.name}</span>
          <span class="bar"><span style:width="{t.total ? Math.min(100, (t.done / t.total) * 100) : 0}%"></span></span>
          <span class="num faint">{bytes(t.done)} / {bytes(t.total)}</span>
          <button class="btn ghost icon sm" title="Cancel" aria-label="Cancel {t.name}" onclick={() => (t.cancelled = true)} disabled={t.cancelled}><X size={12} /></button>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .files {
    position: relative;
    outline: none;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .row.into {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 36px;
    padding: 0 8px 0 10px;
    border-bottom: 1px solid var(--border);
    font-size: var(--fs-sm);
    flex: none;
  }
  .crumbs {
    display: flex;
    align-items: center;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    white-space: nowrap;
    scrollbar-width: none;
  }
  .crumb {
    padding: 2px 4px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    font: inherit;
    cursor: pointer;
  }
  .crumb:last-child {
    color: var(--text);
    font-weight: 600;
  }
  .crumb:hover {
    background: var(--bg-hover);
  }
  .sep {
    color: var(--text-3);
  }
  .spin {
    display: flex;
    animation: spin 0.8s linear infinite;
  }
  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 4px;
  }
  .row {
    display: flex;
    align-items: center;
    width: 100%;
    border-radius: var(--r-sm);
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.hidden {
    opacity: 0.65;
  }
  button.row,
  .main {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1;
    min-width: 0;
    height: 28px;
    padding: 0 8px;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .ic {
    display: flex;
    flex: none;
    color: var(--text-3);
  }
  .ic.dir {
    color: var(--accent);
  }
  .name {
    flex: 1;
    min-width: 0;
  }
  .size,
  .when {
    flex: none;
    color: var(--text-3);
    font-size: 11px;
  }
  .when {
    width: 30px;
    text-align: right;
  }
  .dl {
    flex: none;
    margin-right: 2px;
    opacity: 0;
  }
  .row:hover .dl,
  .dl:focus-visible {
    opacity: 1;
  }
  @media (hover: none) {
    .dl {
      opacity: 1;
    }
  }
  .transfers {
    flex: none;
    max-height: 30%;
    overflow-y: auto;
    padding: 6px 10px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
    font-size: var(--fs-sm);
  }
  .transfer {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 26px;
  }
  .tname {
    flex: 1;
    min-width: 0;
  }
  .bar {
    flex: none;
    width: 80px;
    height: 4px;
    border-radius: 2px;
    background: var(--border);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .empty {
    flex: 1;
  }
</style>
