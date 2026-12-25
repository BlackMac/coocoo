// What the Swarm view calls things.

import { STATE_LABEL } from '../lib/status';
import type { AgentNode, Swarm } from './model';

export const plural = (count: number, one: string, many = `${one}s`): string => `${count.toLocaleString()} ${count === 1 ? one : many}`;

/** Coordinators are mostly called the same: only the project tells them apart. */
export function agentName(node: AgentNode, swarm: Swarm): string {
  if (node.label === undefined) return `Deleted agent ${node.id.slice(0, 6)}`;
  if (node.role !== 'coordinator') return node.label;
  return `${node.label}, ${swarm.groups.find((g) => g.id === node.parent)?.label ?? ''}`;
}

export function stateName(node: AgentNode): string {
  if (node.state === 'deleted') return 'Deleted';
  if (node.state === 'unknown') return 'State unknown';
  return STATE_LABEL[node.state];
}

/** "12 turns", or that nobody counted them. */
export const turns = (node: AgentNode): string => (node.counted ? plural(node.weight, 'turn') : 'turns not counted');
