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
  import { ArrowUp, Download, Eye, EyeOff, File as FileIcon, Folder, FolderGit2, RefreshCw, Upload, X } from '../lib/icons';

  let { agent: a }: { agent: AgentSummary } = $props();

  /** Bytes per `fs.read`/`fs.upload` call: big enough for few round trips, small enough not to hold up other messages on the socket. */
  const CHUNK = 2 << 20;
  /** Per chunk; a slow peer link moves 2 MiB well within it. */
  const CALL_TIMEOUT = 60_000;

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
  let dragging = $state(false);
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

  function encode(blob: Blob): Promise<string> {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => {
        const url = String(reader.result);
        resolve(url.slice(url.indexOf(',') + 1));
      };
      reader.onerror = () => reject(reader.error ?? new Error('Could not read the file'));
      reader.readAsDataURL(blob);
    });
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

  async function upload(file: File, folder: string, overwrite: boolean): Promise<boolean> {
    const path = `${folder}/${file.name}`;
    const t = addTransfer(true, file.name, file.size);
    try {
      let offset = 0;
      do {
        if (t.cancelled) {
          await fleet.call('fs.uploadCancel', { path }, a.hostId).catch(() => {});
          return false;
        }
        const piece = file.slice(offset, offset + CHUNK);
        const data = await encode(piece);
        const done = offset + piece.size >= file.size;
        await fleet.call('fs.upload', { path, offset, data, done, overwrite }, a.hostId, CALL_TIMEOUT);
        offset += piece.size;
        t.done = offset;
      } while (offset < file.size);
      return true;
    } catch (err) {
      ui.error(`Could not upload ${file.name}`, err);
      await fleet.call('fs.uploadCancel', { path }, a.hostId).catch(() => {});
      return false;
    } finally {
      removeTransfer(t);
    }
  }

  /** Uploads one file after another into the folder shown now; asks once before replacing files. */
  function uploadAll(files: File[]) {
    if (!files.length || !dir) return;
    const folder = dir.path;
    const names = new Map(dir.entries.map((e) => [e.name, e]));
    const clash = files.filter((f) => names.has(f.name));
    const dirs = clash.filter((f) => names.get(f.name)?.isDir);
    if (dirs.length) {
      ui.toast('error', 'A folder has that name', dirs.map((f) => f.name).join(', '));
      return;
    }
    const run = async () => {
      let n = 0;
      for (const f of files) if (await upload(f, folder, clash.includes(f))) n++;
      if (n) ui.toast('success', n === 1 ? `Uploaded ${files[0].name}` : `Uploaded ${n} files`);
      void load();
    };
    if (!clash.length) {
      void run();
      return;
    }
    ui.dialog = {
      kind: 'confirm',
      title: clash.length === 1 ? 'Replace file?' : `Replace ${clash.length} files?`,
      message: `${clash.map((f) => f.name).join(', ')} ${clash.length === 1 ? 'exists' : 'exist'} in ${folder}. Replace ${clash.length === 1 ? 'it' : 'them'}?`,
      action: 'Replace',
      danger: true,
      run,
    };
  }

  function hasFiles(e: DragEvent) {
    return !!e.dataTransfer?.types.includes('Files');
  }
  function drop(e: DragEvent) {
    dragging = false;
    if (!hasFiles(e) || !e.dataTransfer) return;
    e.preventDefault();
    const items = [...e.dataTransfer.items];
    const files = [...e.dataTransfer.files];
    // Folders arrive as files that cannot be read.
    const folders = new Set(items.map((it, i) => (it.webkitGetAsEntry?.()?.isDirectory ? files[i]?.name : undefined)).filter(Boolean));
    if (folders.size) ui.toast('info', 'Folders are not uploaded', [...folders].join(', '));
    uploadAll(files.filter((f) => !folders.has(f.name)));
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="files"
  class:drop={dragging}
  ondragover={(e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragging = true;
  }}
  ondragleave={(e) => {
    if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) dragging = false;
  }}
  ondrop={drop}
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
    <button class="btn sm" title="Upload files into this folder (or drop them here)" onclick={() => fileInput?.click()} disabled={!dir}>
      <Upload size={13} /> Upload
    </button>
    <input
      type="file"
      multiple
      hidden
      bind:this={fileInput}
      onchange={(e) => {
        uploadAll([...(e.currentTarget.files ?? [])]);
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
        <div class="row" class:hidden={e.name.startsWith('.')}>
          <button class="main" onclick={() => open(e)} title={e.isDir ? `Open ${e.name}` : `Download ${e.name}`}>
            <span class="ic" class:dir={e.isDir}>
              {#if e.isGit}<FolderGit2 size={14} />{:else if e.isDir}<Folder size={14} />{:else}<FileIcon size={14} />{/if}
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
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .files.drop {
    outline: 2px dashed var(--accent);
    outline-offset: -4px;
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
