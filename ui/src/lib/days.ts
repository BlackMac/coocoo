// Entries of a feed under the day they are of.

const midnight = (at: number) => new Date(at).setHours(0, 0, 0, 0);

/** `entries`, sorted by time, in groups of one day each. */
export function byDay<T extends { at: number }>(entries: T[]): { day: number; entries: T[] }[] {
  const days: { day: number; entries: T[] }[] = [];
  for (const e of entries) {
    const day = midnight(e.at);
    if (days.at(-1)?.day === day) days.at(-1)!.entries.push(e);
    else days.push({ day, entries: [e] });
  }
  return days;
}

export function dayName(at: number, now: number): string {
  const days = Math.round((midnight(now) - midnight(at)) / 86_400_000);
  if (days === 0) return 'Today';
  if (days === 1) return 'Yesterday';
  return new Date(at).toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long' });
}
