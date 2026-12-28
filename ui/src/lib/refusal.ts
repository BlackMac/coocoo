// What a refusal means for the user; the daemon says what happened (`AgentSummary.error`).

import type { AgentRefusal } from './protocol';

/** Anthropic's programs for legitimate work that its filters stop
 *  (https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/categories). */
const PROGRAMS: Record<string, { name: string; url: string }> = {
  cyber: { name: 'Cyber Verification Program', url: 'https://support.claude.com/en/articles/14604842-cyber-verification-program' },
  bio: { name: 'Life Sciences Verification Program', url: 'https://www.anthropic.com/news/life-sciences-verification-program' },
};

export const program = (r: AgentRefusal) => (/\/claude-/.test(r.model) && r.category ? PROGRAMS[r.category] : undefined);

export const providerOf = (model: string) => model.split('/')[0];

/** What going on with `model` means, before the user does it. */
export function consequence(r: AgentRefusal, next: NonNullable<AgentRefusal['next']>): string {
  const to = providerOf(next.model);
  const where = to === providerOf(r.model) ? `The chat stays with ${to}.` : `The whole chat then goes to another provider, ${to}.`;
  return `${where} That model has rules of its own${next.blind ? ' and cannot see images' : ''}.`;
}
