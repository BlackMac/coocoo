// Uploading a file of the user's to a host in chunks (`fs.upload`), and picking the files out of
// a drop. Used by the Files panel and by the composer's file attachments.

import { fleet } from './fleet.svelte';

/** Bytes per `fs.upload` call: big enough for few round trips, small enough not to hold up other messages on the socket. */
export const CHUNK = 2 << 20;
/** Per chunk; a slow peer link moves 2 MiB well within it. */
export const CALL_TIMEOUT = 60_000;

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

/**
 * Uploads `file` to `path` on `host`. `progress` gets the bytes sent so far; `cancelled` is asked
 * before each chunk. Resolves `false` when cancelled; throws on failure. Either way nothing is
 * left behind but a finished file.
 */
export async function uploadFile(
  host: string,
  path: string,
  file: File,
  opts: { overwrite?: boolean; progress?: (sent: number) => void; cancelled?: () => boolean } = {},
): Promise<boolean> {
  try {
    let offset = 0;
    do {
      if (opts.cancelled?.()) {
        await fleet.call('fs.uploadCancel', { path }, host).catch(() => {});
        return false;
      }
      const piece = file.slice(offset, offset + CHUNK);
      const data = await encode(piece);
      const done = offset + piece.size >= file.size;
      await fleet.call('fs.upload', { path, offset, data, done, overwrite: opts.overwrite }, host, CALL_TIMEOUT);
      offset += piece.size;
      opts.progress?.(offset);
    } while (offset < file.size);
    return true;
  } catch (err) {
    await fleet.call('fs.uploadCancel', { path }, host).catch(() => {});
    throw err;
  }
}

/** Whether a drag carries files (not text or a link). */
export function hasFiles(e: DragEvent): boolean {
  return !!e.dataTransfer?.types.includes('Files');
}

/** The files of a drop, apart from folders (which arrive as files that cannot be read). */
export function droppedFiles(dt: DataTransfer): { files: File[]; folders: string[] } {
  const items = [...dt.items];
  const all = [...dt.files];
  const folders = new Set(items.map((it, i) => (it.webkitGetAsEntry?.()?.isDirectory ? all[i]?.name : undefined)).filter((n): n is string => !!n));
  return { files: all.filter((f) => !folders.has(f.name)), folders: [...folders] };
}
