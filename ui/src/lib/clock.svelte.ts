// One shared, coarse clock for relative timestamps (a single timer for the whole UI, paused
// while the page is hidden).

import { createSubscriber } from 'svelte/reactivity';

class Clock {
  value = $state(Date.now());

  constructor() {
    let timer: number | undefined;
    const start = () => {
      clearInterval(timer);
      this.value = Date.now();
      timer = setInterval(() => (this.value = Date.now()), 10_000);
    };
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') start();
      else clearInterval(timer);
    });
    start();
  }
}

export const now = new Clock();

/** The time to the second, for running times. It ticks only while something on screen reads it. */
class Seconds {
  #subscribe = createSubscriber((update) => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });

  get value(): number {
    this.#subscribe();
    return Date.now();
  }
}

export const seconds = new Seconds();
