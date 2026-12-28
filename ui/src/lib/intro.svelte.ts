// Introducing features: each once per user, over all their devices and hosts, at most one a week, at
// a calm moment on the Overview. What an introduction says is the feature's (its dialog), whether one
// is due the daemon's (`intro.*`); this waits for the moment.

import { fleet } from './fleet.svelte';
import { router } from './router.svelte';
import { ui, type Dialog } from './ui.svelte';

export interface Introduction {
  /** Under which the hosts keep that it was shown. */
  name: string;
  /** `about`: the project that gave the occasion. */
  dialog: (about?: { hostId: string; projectId: string }) => Dialog;
  /** Fetches what it shows; it is not waited for longer than `PREPARE_MS`. */
  prepare?: () => Promise<unknown>;
}

// Unnoticed by the user; a little longer than linked hosts may take to count.
const PREPARE_MS = 90_000;
/** Nothing was typed, clicked or scrolled for this long. */
const CALM_MS = 10_000;
const WAIT_MS = 5000;
/** None is due now. */
const LATER_MS = 6 * 3_600_000;
const FIELDS = 'textarea, [contenteditable="true"], input:not([type="checkbox"], [type="radio"], [type="hidden"])';

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
let touched = Date.now();
let watched = false;

/** Something is being written: a field has the focus or holds text. */
function writing(): boolean {
  return [...document.querySelectorAll<HTMLInputElement>(FIELDS)].some((f) => f === document.activeElement || !!(f.value ?? f.textContent)?.trim());
}

function calm(): boolean {
  return (
    fleet.conn === 'open' &&
    router.route.name === 'overview' &&
    document.visibilityState === 'visible' &&
    !ui.dialog &&
    !ui.paletteOpen &&
    !ui.drawerOpen &&
    Date.now() - touched >= CALM_MS &&
    !writing()
  );
}

async function calmed() {
  while (!calm()) await sleep(1000);
}

const unknown = (e: unknown) => (e as { code?: string }).code === 'unknown_method';

/** The first one that is due. A daemon before 0.30 knows only the Improver's. */
async function next(names: string[]) {
  try {
    return await fleet.call('intro.next', { names });
  } catch (e) {
    if (!unknown(e)) throw e;
    const { due, wait } = await fleet.call('intro.due', { name: 'improver' });
    return { name: due ? 'improver' : undefined, about: undefined, wait };
  }
}

/** Shows the introductions `all`, the first ones first, when they are due; call it once, when the
 *  fleet is known. */
export async function introduce(all: Introduction[]): Promise<void> {
  if (!watched) {
    watched = true;
    for (const event of ['keydown', 'pointerdown', 'wheel', 'touchmove']) addEventListener(event, () => (touched = Date.now()), { capture: true, passive: true });
  }
  const names = all.map((i) => i.name);
  for (;;) {
    try {
      const { name, about, wait } = await next(names);
      const intro = all.find((i) => i.name === name);
      if (intro) {
        if (intro.prepare) await Promise.race([intro.prepare().catch(() => {}), sleep(PREPARE_MS)]);
        await calmed();
        // Kept before it is seen: closing the page in the middle counts too. Another device may
        // have shown one meanwhile.
        if ((await fleet.call('intro.show', { name: intro.name })).first) {
          await calmed();
          ui.introduce(intro.dialog(about));
        }
      }
      if (!wait) {
        await sleep(LATER_MS);
        continue;
      }
    } catch (e) {
      if (unknown(e)) return;
    }
    await sleep(WAIT_MS);
  }
}
