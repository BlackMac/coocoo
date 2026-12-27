// One message per limit: linked hosts that share a login run into the same one, and each says so
// (`quota.updated`). The same rules as `crates/coocoo-proto/src/quota_news.rs`.

export interface QuotaEvent {
  provider: string;
  until: number;
  /** Titles. */
  agents: string[];
  over: boolean;
  /** Nobody is paused: less than 10 % is left of a window of days. */
  low?: boolean;
  /** Of these models only. */
  pool?: string;
}

/** Ends that differ by less are the same (ms). */
const SAME = 300_000;

export class QuotaNews {
  #limits = new Map<string, { until: number; agents: Map<string, string[]> }>();
  #low = new Map<string, number>();

  /** What to say now, for all hosts; `loud`: the user has to notice, else it replaces the message
   *  that is there. */
  heard(host: string, e: QuotaEvent): { event: QuotaEvent; loud: boolean } | undefined {
    if (e.low) {
      const k = `${e.provider} ${e.pool ?? ''}`;
      const told = this.#low.get(k);
      this.#low.set(k, e.until);
      return told === undefined || Math.abs(told - e.until) >= SAME ? { event: e, loud: true } : undefined;
    }
    const told = this.#limits.get(e.provider);
    if (e.over) {
      if (told && (!told.agents.delete(host) || told.agents.size)) return undefined;
      this.#limits.delete(e.provider);
      return { event: e, loud: false };
    }
    if (told && Math.abs(told.until - e.until) < SAME) {
      if (told.agents.get(host)?.join('\n') === e.agents.join('\n')) return undefined;
      told.agents.set(host, e.agents);
      return { event: { ...e, until: told.until, agents: [...told.agents.values()].flat() }, loud: false };
    }
    this.#limits.set(e.provider, { until: e.until, agents: new Map([[host, e.agents]]) });
    return { event: e, loud: true };
  }
}
