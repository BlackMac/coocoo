// How roles look, on the canvas and in the legend: a shape of its own each, so that colour is
// never the only difference. Corners for a circle of radius 1 around the origin; none: a circle.

import type { Role } from './model';

const ngon = (n: number, turn: number, r: number): [number, number][] =>
  Array.from({ length: n }, (_, i) => [Math.cos(turn + (i * 2 * Math.PI) / n) * r, Math.sin(turn + (i * 2 * Math.PI) / n) * r]);

export const SHAPES: Record<Role, { corners?: [number, number][]; hole?: boolean }> = {
  agent: {},
  user: { corners: ngon(4, Math.PI / 4, 1.12) },
  coordinator: { corners: ngon(6, 0, 1.08) },
  schedule: { corners: ngon(3, -Math.PI / 2, 1.22) },
  api: { corners: ngon(4, 0, 1.15) },
  unknown: { hole: true },
};

export const ROLES: { role: Role; label: string }[] = [
  { role: 'user', label: 'Started by you' },
  { role: 'agent', label: 'Started by an agent' },
  { role: 'coordinator', label: 'Coordinator' },
  { role: 'schedule', label: 'From a schedule' },
  { role: 'api', label: 'Started via the API' },
  { role: 'unknown', label: 'Origin unknown' },
];
