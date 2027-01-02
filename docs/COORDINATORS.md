# Coordinators and the Improver

A **project coordinator** organises the agents of one project. The **Fleet Coordinator** is one of them that also leads
the others, on all linked hosts. The **Improver** looks after how your agents work and is off at first.

All three are ordinary agents with a role: you talk to them in a chat, and they follow instructions to a language model.
Where Coocoo itself enforces something, this page says so.

- [Project coordinator](#project-coordinator): [handing out work](#handing-out-work), [keep merges to
  yourself](#keep-merges-to-yourself), [questions](#questions-of-its-agents), [rules](#rules-and-models), [tidying
  up](#tidying-up), [daily round](#daily-round), [name](#its-name), [changing the
  folder](#changing-the-projects-folder)
- [Fleet Coordinator](#fleet-coordinator)
- [Improver](#improver)

## Project coordinator

There is one per project and host, in the project's directory. A project you add gets one switched on, whether you add a
folder, a new project or a clone, here or on a linked host. Its agent starts no process before your first message, and its
daily rounds begin only after that, so it costs nothing until you write to it. (A message of another agent, *Run round
now* or making it the Fleet Coordinator starts it, too.)

It is not set up by itself for a project with a [persona](CONFIGURATION.md#project-personas), whose assistant manages
agents already, and for one you add again after you had switched its coordinator off. There, *Coordinator → Set up…* on the
project's page does it.

Talk to it in its chat or from the line on its card on the project's page. The sidebar lists all coordinators in a section
of their own. The “…” menu there has *Config* (switch it off, round time, model, limit, rules) and *Open Project*.

Switching it off stops the rounds and leaves the chat as an ordinary agent. Archiving or deleting that agent switches it
off, too.

### Handing out work

It messages an agent that fits or starts a new one, in its own worktree when another agent is at work in the project's
directory or the task is more than a small fix. Name a card of the board and it starts that card. It starts no further
agent while *Agents at once* (1 to 10, at first 3) agents of the project are at work, yours included.

The work runs in the background. When an agent is done, failed, or waits for you, Coocoo brings its answer to the
coordinator as a report, which starts the next step: a merge, say, and then the release. Reports survive restarts and
arrive once. A ring around the coordinator's status dot shows that agents work for it: blue while they work, amber when one
waits for you, red after an error.

Reports that need nothing from you are folded into one line in the chat; a tap opens it. Errors, questions and the answer
to what you asked always stay open. *Hosts & Settings → Appearance* switches the folding off, per device.

**Merge conflicts.** Before it hands out work or offers you a pull request, it sees which branches collide with the main
branch or with one another, and which build on each other. What collides is resolved by the agent the branch belongs to. When
GitHub finds conflicts in a pull request that is in *Needs you* already, the entry says so and its agent is told. Changes
that are not committed yet are not compared, and it takes git 2.38 or newer.

### Keep merges to yourself

As installed, the coordinator decides when a change is merged and whether somebody checks it first. To keep that for
yourself, once per project:

1. Add a rule in its settings (*Config*):
   > Never merge. Every change ends as a pull request in “Needs you”. I merge it myself.
2. On the project's board, set *When a card is done* to *Commit + push + pull request*.
3. For a hard lock, protect the branch on GitHub. Agents work with your login, and a rule is only an instruction to a
   language model.

### Questions of its agents

When an agent it handed work to asks you something, the coordinator gets the question, too. It answers when its rules, the
task or your conversation settle it; both chats show that the coordinator answered. A real decision of yours it passes on:
the same dialog appears in its chat with a note, and your answer goes straight to the agent. You can also answer in the
agent's own chat; the first answer counts.

Coocoo enforces that secrets and permissions (approvals of tools and plans) are only ever passed on, never answered by the
coordinator. Of a secret it learns that it was saved, never the value. What Coocoo asks you about the coordinator's own
actions stays with you.

### Rules and models

Its rules are free text in `.coocoo/coordinator.md` in the project, with the sections `## Models` and `## Tidying`. The
settings show and edit the file. When no rule says which model and thinking level a kind of task gets, it asks you once,
writes the answer into the file and commits it.

### Tidying up

It archives agents that were idle for a week, earlier when their work is merged, and deletes agents together with worktree
and branch when nothing is lost: no uncommitted file and no commit the base branch lacks (a squash-merged branch counts as
merged). Agents without a worktree are only archived.

For anything else, Coocoo's tools for archiving and deleting show you a confirmation with the facts and act only on your yes.
That also holds for agents that are pinned, at work, waiting for you, prompted by a schedule, on a card in *Doing*, needed
by another agent, or with an open entry in *Needs you*.

### Daily round

At the time you set (at first 07:30) it gets a fresh session, looks at the project's agents, worktrees and board, tidies up,
and leaves a report in the chat and as a card in the inbox that replaces yesterday's. Nobody is there to answer then, so it
asks nothing: what Coocoo would ask you about is refused, and what needs your decision goes into *Needs you*.

A round is skipped while the coordinator is busy and when nothing happened in the project since the last one. *Run round
now* runs one anyway. Your first message on a new day starts a fresh session as well.

### Its name

It is called after its project (“Webshop coordinator”) until it picks a name for itself, once, in a turn it makes anyway.
Click the name in the chat's header to give it another one, or ask it to. A name you gave stays. It cannot call itself
something that could pass for you, Coocoo, the Fleet Coordinator or the Improver.

### Changing the project's folder

*Change folder…* in the project's “…” menu gives a project another folder on the same host. Name, board, schedules, secrets
and settings stay. The coordinator goes on there with your next message, in a fresh session with a note about the chat so
far; while it is working the change is refused. Its rules file is copied unless the new folder has one. Nothing else in
`.coocoo/` is copied, nothing in the old folder changes, and other agents stay where they work.

### Its introduction

Once two agents you started worked in the same project within a day and you have not used a coordinator yet, Coocoo
explains it once on the Overview, at the earliest after a week of use. You find it again under *Hosts & Settings →
Introductions*, where you also switch introductions off. At most one comes a week, for all devices and linked hosts
together.

## Fleet Coordinator

With many projects, one coordinator can lead the others: you tell a single agent what should happen anywhere. Switch it on
in the *Config* of any coordinator; a small project of its own (say, “HQ”) keeps its chat free for this. It stays that
project's coordinator and is marked *Fleet*. It reaches the hosts its own host is linked to, so it belongs on the computer
that links to the others.

What it does in other projects, it does when you ask for it or when its rules say so (section `## Fleet` in its
`.coocoo/coordinator.md`). On its own round it must name such a rule word for word, or Coocoo refuses. The chats of both
coordinators show what changed.

- **Handing out work.** It sees the other coordinators, gives them work and gets their answers as reports, from other
  hosts, too. A link or a daemon that is down for a while loses and repeats nothing. If a coordinator passes the work on,
  you get its interim answer and then the result.
- **Coordinators.** It changes their round time, model, thinking level, limit and rules, switches them on or off, sets one
  up where there is none, and has one run its round. A rules file that changed since it was read is not overwritten.
- **Projects.** It adds an existing folder, a new one (with `git init` if you like) or a clone on any linked host, renames
  projects, sets their dev URLs or gives them another folder. Existing files are never touched. Its own project's folder
  only you can change.
- **Agents.** It stops, renames, pins, hibernates an agent or changes its model or thinking level. It never stops itself
  and puts no agent to sleep that is at work. It can read the whole chat of any agent; secrets are masked as in the app.
- **Boards.** It adds, edits and moves cards, deletes inbox cards, keeps the importers and sets what happens when a card is
  done. Where a coordinator is, only that one starts cards and tidies up the inbox.
- **Schedules.** It lists, creates, changes, pauses, deletes and runs them. As every run costs money, it is told to set up
  a recurring one only when you ask.
- **Questions.** It answers questions waiting in the other coordinators' chats or passes them on to you in its own. In a
  project without a coordinator it does so for every agent. The first answer counts everywhere. Secrets, permissions and
  Coocoo's own confirmations stay yours.
- **What it leaves alone.** It hands no work past a project's coordinator, and it cannot archive or delete agents of other
  projects. Deleting a schedule or a script importer needs your confirmation. It cannot configure the Improver.
- **Its round** looks at the latest reports of the others and gives one short report for all projects. A round still at
  07:30 moves to 08:30, after the others'.

**There is one.** Only you can switch the role on or off, never an agent, and switching off works at once. Hosts that are
offline join when they are back; those with an older Coocoo are listed as too old. If two exist after you linked hosts, each
keeps the hosts that already follow it, both are marked, and you switch one off. If its host is gone for good, *Release* in
the dialog frees the others.

Linked hosts trust each other fully in any case, see
[PROTOCOL.md](PROTOCOL.md#fleet--coocoo-agents-the-fleet-coordinator).

## Improver

Twice a day it goes through the numbers of all linked hosts, notes where things snag (say, a tool that fails in every tenth
call), gets something changed, measures again and says whether it helped. Switch it on under *Hosts & Settings → Improver →
Config*. Until you do, there is no agent, nothing runs, and nothing about it stands in any agent's prompt.

### How independent it is

- **Only suggest** (at first): it puts cards into the inbox of the project concerned. An order you give it becomes a card,
  too.
- **Arrange small things itself:** it may also hand work to a project's coordinator, which may take it on without asking
  you, or start an agent in a project without one. Only what is small, reversible and tested, with the project's own rules
  first. Coocoo checks that such an order really comes from the Improver, also between hosts.

Either way its instructions tell it to ask you before releases, restarts, deletions and anything that costs money.

Coocoo enforces: no starting of agents in *Only suggest*, two improvements at a time, five posts a day, no finding without a
starting value with its source and period, and no result without the value afterwards. It gets no tools to delete or to
schedule runs. The rest its instructions say; like every agent, it has a shell of your account.

### Settings

Model and thinking level, one to six rounds a day (at first 08:00 and 18:00), its mode, its host and your own rules for it. A
round is skipped when nothing happened since the last one. The dialog also shows what its last round and the last 30 days
would have cost at API prices, with the agents it started.

### Its feed

*Improver* in the sidebar, once it is on or has written something: short posts with before and after numbers and details to
unfold. *More of this* and *Less of this* tell it what to write about. An order in the field at the top wakes it at once, or
reaches it when its current turn ends; below it stands what became of it. What coordinators use for its orders is a line of
its own in the bar, as an estimate. While the Improver is off or its host out of reach, the posts stay readable if a linked
host has a copy.

### Fewer needless questions

It counts how often you only answer “yes, do as you say”, and leaves out what is yours to decide anyway: releases,
publishing, deletions, money, access, safety and production. When harmless cases pile up, it proposes a short rule in the
feed that lets agents decide those themselves. You see the exact text and accept or decline it; in no mode does it put a rule
in force itself.

One rule can be in force. It goes to Coocoo's agents on all linked hosts with their next start, while the Improver is on. No
file of yours is changed, `~/.omp/agent/AGENTS.md` neither, and you can end the rule in the feed or in *Config*. Two weeks
later the Improver counts again, also how often you took back what an agent had decided.

### Its host

With several linked hosts you pick one, or *Automatic*. Then Coocoo compares free memory, load and how often each host was off
over the last days, and says in one sentence where it runs and why. It moves only for a lasting reason, once a week at most,
never while it works, and takes findings, posts, orders, rules and settings along. The old chat stays where it was.

When its host is off, it pauses: no other host starts one by itself. In the dialog you can have another host take over from its
copy. When the old host is back, it steps down and hands over what the copy lacked. Only if both run and cannot see each other
are there two until they do again.

There is one for all linked hosts. If two meet when you link hosts, the dialog shows both and you switch one off.

### Switching it off

That stops its work and the agents it started, and ends the rounds and the accepted rule. What a coordinator has already taken
on is finished. Findings, posts and settings stay for when you switch it on again.

### Introducing itself

A new installation explains the Improver once, after a week with five days of work, with an example from your own numbers
where there are enough of them. You find it again under *Hosts & Settings → Improver → What is this?*.
