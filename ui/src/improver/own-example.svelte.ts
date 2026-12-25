// The example from the user's own numbers, which the home host counts when it is first asked.

import { fleet } from '../lib/fleet.svelte';
import type { ImproverExample } from '../lib/protocol';

class OwnExample {
  /** `undefined`: not counted yet; `null`: the numbers do not say enough. */
  found = $state<ImproverExample | null>();
  #running?: Promise<void>;

  load(): Promise<void> {
    return (this.#running ??= this.#ask().finally(() => (this.#running = undefined)));
  }

  async #ask() {
    // As long as the hosts may take to count.
    for (let i = 0; i < 60 && this.found === undefined; i++) {
      const { example, pending } = await fleet.call('improver.example');
      if (!pending) this.found = example ?? null;
      else await new Promise((done) => setTimeout(done, 2000));
    }
  }
}

export const ownExample = new OwnExample();
