// Files for a message: pictures a model can look at go along with it, everything else is uploaded
// to the agent's host first and the message says where it is.

import { base64Bytes, isModelImage, readImage } from './images';
import { newId, ui, type Draft } from './ui.svelte';
import { sizeOf, type Picked, type PickedFile } from './upload';

/** Pictures of one message, in bytes: they travel in one frame with it, which may have 16 MiB as base64. */
const MAX_INLINE = 10 << 20;

/** Adds files to a draft. */
export async function attach(draft: Draft, from: Picked | Promise<Picked>) {
  const { files, folders, problems } = await from;
  const upload = (name: string, entries: PickedFile[], folder = false) => draft.files.push({ id: newId(), name, size: sizeOf(entries), folder, entries, done: 0 });
  let inline = draft.images.reduce((n, im) => n + base64Bytes(im.image.data), 0);
  for (const f of files) {
    if (isModelImage(f.file) && inline + f.file.size <= MAX_INLINE) {
      inline += f.file.size;
      void readImage(f.file).then((im) => (im ? draft.images.push({ id: newId(), ...im }) : upload(f.path, [f])));
    } else upload(f.path, [f]);
  }
  for (const d of folders) upload(d.name, d.files, true);
  if (problems.length) ui.toast('error', 'Not everything is attached', problems.join(' '));
}
