// Hash routing: `#/`, `#/stats`, `#/workflows`, `#/swarm`, `#/p/<host>/<project>`, `#/a/<host>/<agent>[?at=<ms>]`,
// `#/forum[/<host>[/<thread>]]`, `#/feed`, `#/improver`, `#/settings`, `#/vibe`.

export type Route =
  | { name: 'overview' }
  | { name: 'stats' }
  | { name: 'workflows' }
  | { name: 'swarm' }
  | { name: 'project'; host: string; id: string }
  /** `at`: scroll the transcript to this moment (Unix ms), e.g. from a workflow example. */
  | { name: 'agent'; host: string; id: string; at?: number }
  | { name: 'forum'; host?: string; id?: string }
  | { name: 'feed' }
  | { name: 'improver' }
  | { name: 'settings' }
  /** Full-screen controller view: every agent's state on one display, answers and prompts by voice. */
  | { name: 'vibe' };

function parse(hash: string): Route {
  const [path, query = ''] = hash.replace(/^#\/?/, '').split('?');
  const parts = path.split('/').filter(Boolean).map(decodeURIComponent);
  if (parts[0] === 'p' && parts.length === 3) return { name: 'project', host: parts[1], id: parts[2] };
  if (parts[0] === 'a' && parts.length === 3) {
    const at = Number(new URLSearchParams(query).get('at'));
    return { name: 'agent', host: parts[1], id: parts[2], ...(at > 0 ? { at } : {}) };
  }
  if (parts[0] === 'forum') return { name: 'forum', host: parts[1], id: parts[2] };
  if (parts[0] === 'feed') return { name: 'feed' };
  if (parts[0] === 'improver') return { name: 'improver' };
  if (parts[0] === 'settings') return { name: 'settings' };
  if (parts[0] === 'stats') return { name: 'stats' };
  if (parts[0] === 'workflows') return { name: 'workflows' };
  if (parts[0] === 'swarm') return { name: 'swarm' };
  if (parts[0] === 'vibe') return { name: 'vibe' };
  return { name: 'overview' };
}

export function href(route: Route): string {
  switch (route.name) {
    case 'overview':
      return '#/';
    case 'stats':
      return '#/stats';
    case 'workflows':
      return '#/workflows';
    case 'swarm':
      return '#/swarm';
    case 'settings':
      return '#/settings';
    case 'forum':
      return ['#/forum', ...[route.host, route.id].filter((x) => x !== undefined).map(encodeURIComponent)].join('/');
    case 'feed':
      return '#/feed';
    case 'improver':
      return '#/improver';
    case 'vibe':
      return '#/vibe';
    case 'project':
      return `#/p/${encodeURIComponent(route.host)}/${encodeURIComponent(route.id)}`;
    case 'agent':
      return `#/a/${encodeURIComponent(route.host)}/${encodeURIComponent(route.id)}${route.at ? `?at=${route.at}` : ''}`;
  }
}

class Router {
  route = $state<Route>(parse(location.hash));

  constructor() {
    window.addEventListener('hashchange', () => {
      this.route = parse(location.hash);
    });
  }

  go(route: Route): void {
    const h = href(route);
    if (location.hash !== h) location.hash = h;
  }
}

export const router = new Router();
