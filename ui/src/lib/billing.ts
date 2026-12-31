import type { ProviderUsage } from './protocol';

/** How an agent's cost figure relates to money: tokens priced at API rates either way, but billed
 *  per token only when the provider is used with an API key. */
export interface Billing {
  /** omp is logged in to the provider with a subscription (it reports a quota for an account). */
  subscription: boolean;
  /** The subscription's plan, where the provider names it. */
  plan?: string;
  /** Tooltip for the cost figure. */
  title: string;
}

/** `usage` is `agents.usage` for the agent's model; undefined while it is not loaded (or failed). */
export function billing(provider: string | undefined, usage: ProviderUsage | undefined): Billing {
  const base = 'API equivalent: what the tokens would cost at API prices.';
  if (usage?.accounts.length) {
    const plan = usage.accounts.map((a) => a.plan).find(Boolean);
    return {
      subscription: true,
      plan,
      title: `${base} ${provider ?? 'The provider'} is used with a subscription${plan ? ` (${plan})` : ''} here, which is billed by plan and quota, not per token: this is not money spent.`,
    };
  }
  return {
    subscription: false,
    title: usage
      ? `${base} No subscription login for ${provider ?? 'the provider'} on this host: with an API key, this is roughly what is billed.`
      : `${base} Billed per token only when the provider is used with an API key; a subscription is billed by plan.`,
  };
}
