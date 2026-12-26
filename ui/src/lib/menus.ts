// The "…" menus of agents and projects: the agent page, the project page and the sidebar rows
// offer the same actions, built here.

import type { Component } from 'svelte';
import { copyText } from './clipboard';
import { fleet, key } from './fleet.svelte';
import { editorLink, openEditor } from './editor.svelte';
import { folderLabel, openFolder } from './external';
import { fetchProject } from './git.svelte';
import { Archive, ArrowDownToLine, Code, Copy, FolderGit2, FolderOpen, FolderPen, Moon, Pencil, Pin, PinOff, Plus, Settings, Trash2 } from './icons';
import type { AgentSummary, Project } from './protocol';
import { router } from './router.svelte';
import { ui } from './ui.svelte';

export interface MenuItem {
  label: string;
  icon?: Component<{ size?: number }>;
  danger?: boolean;
  disabled?: boolean;
  run: () => void;
}

export function copy(text: string) {
  copyText(text).then(() => ui.toast('success', 'Copied'), (err) => ui.error('Copy failed', err));
}

async function lifecycle(a: AgentSummary, method: 'agents.hibernate' | 'agents.archive', label: string) {
  try {
    fleet.agents[key(a.hostId, a.id)] = await fleet.call(method, { id: a.id }, a.hostId);
  } catch (err) {
    ui.error(`${label} failed`, err);
  }
}

/** What becomes of what the agent still has in “Needs you”; empty when nothing is open. */
function needsNote(a: AgentSummary): string {
  const open = Object.values(fleet.needs).filter((n) => n.hostId === a.hostId && n.author.id === a.id && !n.closed);
  if (!open.length) return '';
  const led = a.role !== 'coordinator' && fleet.coordinator(a.hostId, a.projectId)?.enabled;
  const decisions = open.some((n) => n.kind === 'decision') ? (led ? ' Answers to its decisions go to the coordinator.' : ' Its decisions are closed, as nobody would take the answer.') : '';
  return ` It has ${open.length} open ${open.length === 1 ? 'entry' : 'entries'} in Needs you; to-dos stay.${decisions}`;
}

function archiveAgent(a: AgentSummary) {
  const note = needsNote(a);
  if (!note) return void lifecycle(a, 'agents.archive', 'Archive');
  ui.dialog = { kind: 'confirm', title: 'Archive agent', message: `Archive “${fleet.nameOf(a)}”?${note}`, action: 'Archive', run: () => lifecycle(a, 'agents.archive', 'Archive') };
}

/** Asks, then deletes the agent; leaves its page when it is the open one. */
export function deleteAgent(a: AgentSummary, removeWorktree: boolean, deleteBranch = false) {
  ui.dialog = {
    kind: 'confirm',
    title: deleteBranch ? 'Clean up worktree' : 'Delete agent',
    message: (deleteBranch
      ? `Delete “${fleet.nameOf(a)}”, its session, the worktree ${a.worktree?.path} and the branch ${a.worktree?.branch}? Everything on it is merged.`
      : removeWorktree
        ? `Delete “${fleet.nameOf(a)}”, its session and the worktree ${a.worktree?.path}? Uncommitted work in the worktree is lost.`
        : `Delete “${fleet.nameOf(a)}” and its session? The working directory is kept.`) + needsNote(a),
    action: 'Delete',
    danger: true,
    run: async () => {
      await fleet.call('agents.delete', { id: a.id, removeWorktree, deleteBranch }, a.hostId);
      const r = router.route;
      if (r.name === 'agent' && r.host === a.hostId && r.id === a.id) {
        router.go(a.projectId ? { name: 'project', host: a.hostId, id: a.projectId } : { name: 'overview' });
      }
    },
  };
}

/**
 * `rename` adds a Rename entry (the pages rename in place, by clicking the title). A coordinator
 * has its own section in the sidebar, so pinning means nothing for it; it gets its settings and
 * its project instead.
 */
export function agentMenu(a: AgentSummary, rename?: () => void): MenuItem[] {
  const projectId = a.role === 'coordinator' ? fleet.project(a.hostId, a.projectId)?.id : undefined;
  return [
    ...(projectId
      ? [
          { label: 'Config', icon: Settings, run: () => (ui.dialog = { kind: 'coordinator', hostId: a.hostId, projectId }) },
          { label: 'Open Project', icon: FolderGit2, run: () => openProject(a.hostId, projectId) },
        ]
      : [
          a.pinnedAt
            ? { label: 'Unpin', icon: PinOff, run: () => pinAgent(a, false) }
            : { label: 'Pin to top', icon: Pin, run: () => pinAgent(a, true) },
        ]),
    ...(rename ? [{ label: 'Rename', icon: Pencil, run: rename }] : []),
    ...openItems(a.hostId, a.cwd),
    { label: 'Hibernate', icon: Moon, disabled: ['hibernated', 'stopped'].includes(a.status), run: () => lifecycle(a, 'agents.hibernate', 'Hibernate') },
    { label: 'Archive', icon: Archive, disabled: a.status === 'stopped', run: () => archiveAgent(a) },
    { label: 'Delete', icon: Trash2, danger: true, run: () => deleteAgent(a, false) },
    ...(a.worktree ? [{ label: 'Delete with worktree', icon: Trash2, danger: true, run: () => deleteAgent(a, true) }] : []),
  ];
}

/** Opens the project's page and shows its row in the sidebar tree. */
export function openProject(host: string, id: string) {
  router.go({ name: 'project', host, id });
  ui.revealProject = { key: key(host, id), n: (ui.revealProject?.n ?? 0) + 1 };
}

/** Pinned agents head the sidebar on every device (`agents.pin`). */
export function pinAgent(a: AgentSummary, pinned: boolean) {
  fleet
    .call('agents.pin', { id: a.id, pinned }, a.hostId)
    .then((s) => (fleet.agents[key(a.hostId, a.id)] = s))
    .catch((err) => ui.error(pinned ? 'Pin failed' : 'Unpin failed', err));
}

export function renameAgent(a: AgentSummary, title: string) {
  fleet
    .call('agents.rename', { id: a.id, title }, a.hostId)
    .then((s) => (fleet.agents[key(a.hostId, a.id)] = s))
    .catch((err) => ui.error('Rename failed', err));
}

export function renameProject(p: Project, name: string) {
  fleet
    .call('projects.update', { id: p.id, name }, p.hostId)
    .then((np) => (fleet.projects[key(p.hostId, p.id)] = np))
    .catch((err) => ui.error('Rename failed', err));
}

/** Asks, then removes the project from Coocoo; leaves its page when it is the open one. */
export function removeProject(p: Project) {
  ui.dialog = {
    kind: 'confirm',
    title: 'Remove project',
    message: `Remove “${p.name}” from Coocoo? Files on disk are not touched.`,
    action: 'Remove',
    danger: true,
    run: async () => {
      await fleet.call('projects.remove', { id: p.id }, p.hostId);
      delete fleet.projects[key(p.hostId, p.id)];
      const r = router.route;
      if (r.name === 'project' && r.host === p.hostId && r.id === p.id) router.go({ name: 'overview' });
    },
  };
}

/**
 * The project page has its own buttons for a new agent and fetching and renames in place; the
 * sidebar (`full`) offers them in the menu.
 */
export function projectMenu(p: Project, full?: { rename: () => void }): MenuItem[] {
  return [
    ...(full
      ? [
          { label: 'New agent', icon: Plus, run: () => (ui.dialog = { kind: 'newAgent', hostId: p.hostId, projectId: p.id }) },
          { label: 'Rename', icon: Pencil, run: full.rename },
          ...(p.git ? [{ label: 'Fetch', icon: ArrowDownToLine, run: () => void fetchProject(p) }] : []),
        ]
      : []),
    ...openItems(p.hostId, p.path),
    { label: 'Copy path', icon: Copy, run: () => copy(p.path) },
    { label: 'Change folder…', icon: FolderPen, run: () => (ui.dialog = { kind: 'projectFolder', hostId: p.hostId, projectId: p.id }) },
    { label: 'Remove project', icon: Trash2, danger: true, run: () => removeProject(p) },
  ];
}

/** "Open in Finder" (desktop app, this computer only) and "Open in VS Code" (also over SSH). */
function openItems(host: string, path: string): MenuItem[] {
  const items: MenuItem[] = [];
  const folder = folderLabel(host);
  if (folder) items.push({ label: folder, icon: FolderOpen, run: () => openFolder(path) });
  const link = editorLink(host, path);
  if (link) items.push({ label: link.label, icon: Code, run: () => openEditor(link.url) });
  return items;
}
