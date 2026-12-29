// The user's files on their way to a host: taking them out of a drop or a paste (any type, and
// folders with what is in them), and uploading them in chunks (`fs.upload`). Used by the Files
// panel and for the files attached to a message.

import { files as count } from './attached';
import { RpcError } from './client';
import { fleet } from './fleet.svelte';
import { bytes } from './format';

/** Bytes per `fs.upload` call: big enough for few round trips, small enough not to hold up other messages on the socket. */
export const CHUNK = 2 << 20;
/** Per chunk; a slow peer link moves 2 MiB well within it. */
export const CALL_TIMEOUT = 60_000;
/** What a folder may hold: beyond that it is most likely a mistake (`node_modules`), and an archive goes faster. */
const MAX_FOLDER_FILES = 2000;
const MAX_FOLDER_BYTES = 2 * 1024 ** 3;

// ─── Taking files ────────────────────────────────────────────────────────────────────────────

export interface PickedFile {
  /** Its name; in a folder the path below it, with `/`. */
  path: string;
  file: File;
}

export interface PickedFolder {
  name: string;
  files: PickedFile[];
}

/** What a drop, a paste or a file dialog brought. */
export interface Picked {
  files: PickedFile[];
  folders: PickedFolder[];
  /** What cannot be taken, and why: sentences for the user. */
  problems: string[];
}

export const sizeOf = (files: PickedFile[]) => files.reduce((n, f) => n + f.file.size, 0);

/** macOS may hand names over with `u` and `¨` apart: other systems would see another name. */
const nameOf = (f: { name: string }) => f.name.normalize('NFC');

export const pickedFiles = (files: Iterable<File> | null | undefined): Picked => ({
  files: [...(files ?? [])].map((file) => ({ path: nameOf(file), file })),
  folders: [],
  problems: [],
});

async function readFolder(folder: FileSystemDirectoryEntry): Promise<PickedFolder> {
  const files: PickedFile[] = [];
  let size = 0;
  const walk = async (dir: FileSystemDirectoryEntry, prefix: string) => {
    const reader = dir.createReader();
    for (;;) {
      // Some at a time, until there are none left.
      const entries = await new Promise<FileSystemEntry[]>((ok, no) => reader.readEntries(ok, no));
      if (!entries.length) return;
      for (const e of entries) {
        const path = prefix + nameOf(e);
        if (e.isDirectory) {
          await walk(e as FileSystemDirectoryEntry, `${path}/`);
          continue;
        }
        const file = await new Promise<File>((ok, no) => (e as FileSystemFileEntry).file(ok, no)).catch(() => {
          throw new Error(`“${path}” in it cannot be read.`);
        });
        files.push({ path, file });
        size += file.size;
        if (files.length > MAX_FOLDER_FILES) throw new Error(`It has more than ${count(MAX_FOLDER_FILES)}. Pack it into an archive (ZIP) first.`);
        if (size > MAX_FOLDER_BYTES) throw new Error(`It has more than ${bytes(MAX_FOLDER_BYTES)}. Pack it into an archive (ZIP) first.`);
      }
    }
  };
  await walk(folder, '');
  if (!files.length) throw new Error('It has no files.');
  return { name: nameOf(folder), files };
}

/** The files of a drop or a paste. Has to be called within the event: its data is gone afterwards. */
export async function picked(data: DataTransfer): Promise<Picked> {
  const files: File[] = [];
  const dirs: FileSystemDirectoryEntry[] = [];
  for (const item of data.items) {
    if (item.kind !== 'file') continue;
    const entry = item.webkitGetAsEntry?.();
    const file = entry?.isDirectory ? null : item.getAsFile();
    if (file) files.push(file);
    else if (entry?.isDirectory) dirs.push(entry as FileSystemDirectoryEntry);
  }
  const out = pickedFiles(files.length || dirs.length ? files : data.files);
  for (const dir of dirs) {
    try {
      out.folders.push(await readFolder(dir));
    } catch (err) {
      out.problems.push(`“${nameOf(dir)}” is left out. ${err instanceof Error ? err.message : 'It cannot be read.'}`);
    }
  }
  return out;
}

/** The files the user pastes; `undefined` (and the paste goes on as text) when there are none. */
export function pasted(e: ClipboardEvent): Promise<Picked> | undefined {
  if (!e.clipboardData?.files.length) return;
  e.preventDefault();
  return picked(e.clipboardData);
}

// ─── Uploading ───────────────────────────────────────────────────────────────────────────────

function encode(blob: Blob): Promise<string> {
  // Of nothing, some browsers make a URL without data.
  if (!blob.size) return Promise.resolve('');
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(',') + 1));
    };
    reader.onerror = () => reject(new Error('The file cannot be read. It may have been moved, changed or deleted.'));
    reader.readAsDataURL(blob);
  });
}

/** Uploads running now: `<host> <path>`. */
const active = new Set<string>();

/** Whether an upload failed because the host cannot be reached, so the next one would fail as well. */
export const lostConnection = (err: unknown) => err instanceof RpcError && (err.code === 'unavailable' || err.code === 'timeout');

/** Removes what arrived of an upload given up, as soon as the host can be reached again. */
async function giveUp(host: string, path: string, root: string | undefined) {
  for (let i = 0; i < 100 && !active.has(`${host} ${path}`); i++) {
    try {
      await fleet.call('fs.uploadCancel', { path, root }, host);
      return;
    } catch (err) {
      if (!lostConnection(err)) return;
      await new Promise((done) => setTimeout(done, 5000));
    }
  }
}

/**
 * Uploads `file` to `path` on `host`; with `root`, it cannot get outside that directory, and the
 * folders missing below it are created. `progress` gets the bytes sent so far; `cancelled` is
 * asked before each chunk. Resolves `false` when cancelled; throws on failure. Either way nothing
 * is left behind but a finished file.
 */
export async function uploadFile(
  host: string,
  path: string,
  file: File,
  opts: { root?: string; overwrite?: boolean; progress?: (sent: number) => void; cancelled?: () => boolean } = {},
): Promise<boolean> {
  const id = `${host} ${path}`;
  const { root, overwrite } = opts;
  let finished = false;
  active.add(id);
  try {
    let offset = 0;
    do {
      if (opts.cancelled?.()) return false;
      const piece = file.slice(offset, offset + CHUNK);
      const data = await encode(piece);
      const done = offset + piece.size >= file.size;
      await fleet.call('fs.upload', { path, root, offset, data, done, overwrite }, host, CALL_TIMEOUT);
      offset += piece.size;
      opts.progress?.(offset);
    } while (offset < file.size);
    return (finished = true);
  } catch (err) {
    if (root && path.slice(root.length + 1).includes('/') && err instanceof RpcError && err.code === 'not_found')
      throw new Error('The folder is gone, or the Coocoo on that computer is too old to take folders.');
    throw err;
  } finally {
    active.delete(id);
    if (!finished) void giveUp(host, path, root);
  }
}
