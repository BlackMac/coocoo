// The lines that tell an agent where the files attached to a message are, and reading them back
// for the chat.

export interface Attached {
  /** On the agent's host; a folder read back ends with `/`. */
  path: string;
  name: string;
  /** As shown: `1.2 MB`. */
  size: string;
  /** Of a folder: how many files are in it. */
  count?: number;
}

export const files = (n: number) => `${n.toLocaleString('en')} file${n === 1 ? '' : 's'}`;

/** What a message says of its files. */
export function attachedNote(list: Attached[]): string {
  if (!list.length) return '';
  const lines = list.map((f) => {
    // A name is one line, whatever it consists of.
    const name = f.name.replace(/\p{Cc}/gu, ' ');
    return f.count === undefined ? `- ${f.path} (${name}, ${f.size})` : `- ${f.path}/ (${name}/, ${files(f.count)}, ${f.size})`;
  });
  const one = list.length === 1;
  return `[Attached ${one ? 'file' : 'files'}, saved on this host; read ${one ? 'it' : 'them'} from ${one ? 'this path' : 'these paths'}:]\n${lines.join('\n')}`;
}

const LINE = String.raw`- .+? \(.+, [\d.]+ [KMGT]?B\)`;
const NOTE = new RegExp(String.raw`^\[Attached files?, saved on this host; read (?:it|them) from (?:this path|these paths):\]((?:\n${LINE}(?=\n|$))+)`, 'gm');

/** A message's text, taken apart into what was written and the files attached. */
export function splitAttached(text: string): (string | Attached[])[] {
  const out: (string | Attached[])[] = [];
  const say = (s: string) => s.trim() && out.push(s.trim());
  let last = 0;
  for (const m of text.matchAll(NOTE)) {
    say(text.slice(last, m.index));
    out.push(
      m[1]
        .trim()
        .split('\n')
        .map((line) => {
          const [, path, name, size] = /^- (.+?) \((.+), ([^,]+)\)$/.exec(line)!;
          const folder = path.endsWith('/') ? /^(.+)\/, ([\d,]+) files?$/.exec(name) : null;
          return folder ? { path, name: folder[1], size, count: Number(folder[2].replaceAll(',', '')) } : { path, name, size };
        }),
    );
    last = m.index + m[0].length;
  }
  say(text.slice(last));
  return out;
}
