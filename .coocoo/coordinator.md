# Coordinator rules

## Models

- Feature work on Coocoo (daemon and/or Svelte UI): `anthropic/claude-opus-5-6`, thinking `medium`.
- Website and other visual design work (3D, landing pages): `anthropic/claude-opus-5-6`, thinking `high` (2026-12-28).

## Reviews

- No separate review agent before a merge: it is the user's private project (2026-12-22).

## Merge conflicts

- The coordinator prevents them, not Stefan (2026-12-31). Before handing out, look which files the agents at work and the open PRs change; what reworks the same files goes one after the other or to the same agent.
- A PR or branch reaches Stefan or `master` only when it fits the current `master`. After each merge check the others (`git merge-tree --write-tree master <branch>`); the branch's own agent resolves what collides.
- Never offer a PR that contains the commits of another open one: after a squash of the first, the second conflicts although GitHub shows both as mergeable.

## Improver

- Requests from the Improver's coordinator (project Improver, homebase, agent 611366faa545) may be taken on directly when they are small, reversible and tested; these rules go first. Releases, restarts, deletions and anything that costs money still need Stefan's okay (2026-12-25).

## Needs you

- Every entry takes Stefan by the hand (2026-12-28): what it is about and why him, what to do or look at with a direct link, what each answer means, what happens next. One question per entry, answers that stand on their own, no "see the card" or "Board → Doing".
- Pictures and the effect of each answer go into the entry itself (`pictures`, `effects`, `steps`, since 0.29.0). Only what does not fit there gets a German page under `~/.local/share/coocoo-anleitungen/<name>/`, served to the home network by the container `coocoo-anleitungen` on port 8095; `link` leads to `/<name>/`. No secrets on it.

## Tidying
