// A scroll area that follows its end until the user scrolls up: chats and subagent transcripts.

/** How close to the end scrolling down counts as being back there. */
const NEAR = 40;

export class Tail {
  /** The view follows the end. */
  stick = $state(true);
  #el: HTMLElement | undefined;
  /** Following: the furthest it got. Else: where the view was last. */
  #mark = 0;

  /** For an effect. Follows `content` as it grows (new items, streaming text) and `el` as it changes (composer, keyboard). */
  attach(el: HTMLElement, content: HTMLElement): () => void {
    this.#el = el;
    this.#mark = el.scrollTop;
    const ro = new ResizeObserver(() => this.follow());
    ro.observe(content);
    ro.observe(el);
    return () => {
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
    if (this.stick) {
      // The browser itself moves the view up only when the content shrinks (a fold closes) or the view
      // grows (the composer empties), and then just to the new end. Anything above that is the user,
      // whatever was added meanwhile. 1 px: `scrollTop` has fractions, the heights do not.
      if (top < Math.min(this.#mark, end) - 1) {
        this.stick = false;
        this.#mark = top;
      } else this.#mark = Math.max(this.#mark, Math.min(top, end)); // iOS bounces beyond the end.
    } else {
      if (end - top <= 1 || (top > this.#mark && end - top < NEAR)) this.stick = true;
      this.#mark = top;
    }
  }
}
