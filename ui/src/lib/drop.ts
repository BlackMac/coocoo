// Places the user can drop files on.

import { picked, type Picked } from './upload';

/** A drag that began in Coocoo itself (a card, a picture in the chat): browsers call pictures files, too. */
let own = false;
/** The latest drop that a place took. */
let taken: DragEvent | undefined;

const hasFiles = (e: DragEvent) => !!e.dataTransfer?.types.includes('Files');

export interface DropPlace {
  /** Files are held over `target` in this place; `null` when they left it. */
  over: (target: Element | null) => void;
  /** They were dropped there; what they are is known a moment later. */
  drop: (files: Promise<Picked>, target: Element) => void;
}

/** Makes an element take files (`{@attach fileDrop(…)}`). */
export function fileDrop({ over, drop }: DropPlace) {
  return (node: HTMLElement) => {
    // The element entered last: leaving any other one goes on inside. (Not every browser says
    // where a drag goes when it leaves.)
    let inside: EventTarget | null = null;
    const listeners = {
      dragenter: (e: DragEvent) => {
        inside = e.target;
      },
      dragover: (e: DragEvent) => {
        if (!hasFiles(e)) return;
        e.preventDefault();
        if (!own) over(e.target as Element);
      },
      dragleave: (e: DragEvent) => {
        if (e.target === inside) over(null);
      },
      drop: (e: DragEvent) => {
        over(null);
        if (!hasFiles(e) || !e.dataTransfer) return;
        e.preventDefault();
        if (own || taken === e) return;
        taken = e;
        drop(picked(e.dataTransfer), e.target as Element);
      },
    };
    const each = Object.entries(listeners) as [keyof typeof listeners, (e: DragEvent) => void][];
    for (const [type, listener] of each) node.addEventListener(type, listener);
    return () => {
      for (const [type, listener] of each) node.removeEventListener(type, listener);
    };
  };
}

/** Files dropped anywhere else: without this the browser would open them instead of Coocoo. */
export function guardDrops(missed: () => void) {
  addEventListener('dragstart', () => (own = true), true);
  addEventListener('dragend', () => (own = false), true);
  // Says nothing when what was dragged is gone by then; the pointer moves only when nothing is dragged.
  addEventListener('pointermove', () => (own = false), true);
  const root = document.documentElement;
  fileDrop({
    // Frames would take the drag for themselves (app.css).
    over: (target) => root.classList.toggle('files-over', !!target),
    drop: missed,
  })(root);
}
