// A scroll area that follows its end until the user scrolls up: chats and subagent transcripts.

/** How close to the end scrolling down counts as being back there. */
const NEAR = 40;
/** How long a scroll counts as the effect of a key, of a turn of the wheel or of content that grew, in ms. */
const EFFECT = 500;
/** Keys that scroll up; so does Shift with the space bar. */
const UP = ['PageUp', 'ArrowUp', 'Home'];

export class Tail {
  /** The view follows the end. */
  stick = $state(true);
  #el: HTMLElement | undefined;
  /** Following: the furthest it got. Else: where the view was last. */
  #mark = 0;
  /** The end as last known, and when it last changed. */
  #end = 0;
  #changed = -Infinity;
  /** When the user last did what can scroll up; Infinity while a button is held (scrollbar, selection). */
  #input = -Infinity;

  /** For an effect. Follows `content` as it grows (new items, streaming text) and `el` as it changes (composer, keyboard). */
  attach(el: HTMLElement, content: HTMLElement): () => void {
    this.#el = el;
    this.#mark = el.scrollTop;
    const ro = new ResizeObserver(() => this.follow());
    ro.observe(content);
    ro.observe(el);
    const off = new AbortController();
    const on = <K extends keyof WindowEventMap>(target: EventTarget, type: K, heard: (e: WindowEventMap[K]) => void) =>
      target.addEventListener(type, heard as EventListener, { passive: true, capture: true, signal: off.signal });
    const input = () => (this.#input = performance.now());
    on(el, 'wheel', (e) => e.deltaY < 0 && input());
    on(el, 'touchmove', input);
    on(window, 'keydown', (e) => (UP.includes(e.key) || (e.key === ' ' && e.shiftKey)) && input());
    on(el, 'pointerdown', () => (this.#input = Infinity));
    // Browsers differ in whether they report the release of a scrollbar: the next move tells, too.
    const released = (e: PointerEvent) => this.#input === Infinity && !e.buttons && input();
    for (const type of ['pointerup', 'pointercancel', 'pointermove'] as const) on(window, type, released);
    return () => {
      off.abort();
      ro.disconnect();
      this.#el = undefined;
    };
  }

  /** To the end, if the view follows it. */
  follow() {
    const el = this.#el;
    if (!el || !this.stick) return;
    el.scrollTop = el.scrollHeight;
    this.#mark = el.scrollTop;
    this.#extent(el.scrollHeight - el.clientHeight);
  }

  #extent(end: number) {
    if (end !== this.#end) this.#changed = performance.now();
    this.#end = end;
  }

  /** Follows the end from now on. */
  toEnd(smooth = false) {
    this.stick = true;
    if (!smooth) return this.follow();
    if (this.#el) this.#mark = this.#el.scrollTop;
    this.#el?.scrollTo({ top: this.#el.scrollHeight, behavior: 'smooth' });
  }

  /** For `onscroll`. */
  scrolled() {
    const el = this.#el;
    if (!el) return;
    const top = el.scrollTop;
    const end = el.scrollHeight - el.clientHeight;
    this.#extent(end);
    if (this.stick) {
      // The browser itself moves the view up only when the content shrinks (a fold closes) or the view
      // grows (the composer empties), and then just to the new end. 1 px: `scrollTop` has fractions,
      // the heights do not.
      if (top < Math.min(this.#mark, end) - 1) {
        // But WebKit on macOS can also throw it back when content grows, to the very top when it had
        // just become scrollable. So while something changes, only what the user did counts. At rest
        // everything does: the browser's search and screen readers scroll without any input.
        const now = performance.now();
        if (now - this.#input > EFFECT && now - this.#changed < EFFECT) return this.follow();
        this.stick = false;
        this.#mark = top;
      } else this.#mark = Math.max(this.#mark, Math.min(top, end)); // iOS bounces beyond the end.
    } else {
      if (end - top <= 1 || (top > this.#mark && end - top < NEAR)) this.stick = true;
      this.#mark = top;
    }
  }
}
