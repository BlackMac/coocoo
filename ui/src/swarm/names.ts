// What the Swarm view calls things.

import { STATE_LABEL } from '../lib/status';
import type { AgentNode, Swarm } from './model';

export const plural = (count: number, one: string, many = `${one}s`): string => `${count.toLocaleString()} ${count === 1 ? one : many}`;

/** Coordinators with the project they belong to, unless they are called after it. */
export function agentName(node: AgentNode, swarm: Swarm): string {
  if (node.label === undefined) return `Deleted agent ${node.id.slice(0, 6)}`;
  if (node.role !== 'coordinator') return node.label;
  const project = swarm.groups.find((g) => g.id === node.parent)?.label;
  return !project || node.label.startsWith(`${project} coordinator`) ? node.label : `${node.label}, ${project}`;
}

export function stateName(node: AgentNode): string {
  if (node.state === 'deleted') return 'Deleted';
  if (node.state === 'unknown') return 'State unknown';
  return STATE_LABEL[node.state];
}

/** "12 turns", or that nobody counted them. */
export const turns = (node: AgentNode): string => (node.counted ? plural(node.weight, 'turn') : 'turns not counted');
