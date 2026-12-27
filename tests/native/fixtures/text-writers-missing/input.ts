// Functions that return a text or `undefined` add that to their caller's text too, where a missing
// one is `undefined` in a template, and those that contain functions do.

interface Entry {
  name: string;
  label?: string;
  children: Entry[];
}

function label(entry: Entry): string | undefined {
  if (entry.name === 'none') return undefined;
  if (entry.name === 'nothing') return;
  if (entry.label !== undefined) return entry.label;
  if (entry.name.length > 6) return `${entry.name.slice(0, 5)}…${entry.children.length}`;
}

function quoted(entry: Entry, depth: number): string | undefined {
  const inner = entry.children.map((child) => `<${quoted(child, depth + 1)}>`).join(', ');
  if (depth > 2) return undefined;
  return inner === '' ? label(entry) : `${label(entry)}: ${inner}`;
}

// Its closures are values, one of them long, and it has a function of its own.
function described(entries: Entry[], seen: Map<string, number>): string {
  let result = '[';
  const count = (name: string): number => {
    const times = (seen.get(name) ?? 0) + 1;
    seen.set(name, times);
    return times;
  };
  function shown(entry: Entry): string {
    return `${entry.name}×${count(entry.name)}`;
  }
  const checks: (() => string)[] = [];
  for (const entry of entries) {
    result += shown(entry) + ' ';
    checks.push(() => {
      const times = seen.get(entry.name);
      if (times === undefined) return 'never';
      if (times > 2) return `often (${times})`;
      return times === 1 ? 'once' : 'twice';
    });
    if (entry.children.length > 0) result += described(entry.children, seen);
  }
  return `${result}${checks.map((check) => check()).join('/')}]`;
}

function text(x: { value: any }): string | undefined {
  if (x.value === null) return undefined;
  return String(x.value).replace('a', () => `${x.value.length}`);
}

export function main(): void {
  const leaf = (name: string, children: Entry[] = []): Entry => ({ name, children });
  const tree = leaf('root', [
    leaf('none'),
    leaf('nothing', [leaf('a rather long name', [leaf('deep', [leaf('deeper')])])]),
    { name: 'labelled', label: 'Label', children: [leaf('none')] },
  ]);
  console.log(quoted(tree, 0));
  console.log(`${label(leaf('none'))}|${label(leaf('nothing'))}|${label(leaf('short'))}|` + label(leaf('longer name')));
  let all = '';
  for (const entry of tree.children) all += label(entry);
  console.log(all, [label(leaf('none')), label(leaf('longest'))].join('-'));
  console.log(tree.children.map((it) => label(it)).join());
  console.log(described([tree, tree], new Map()));
  console.log(`${text({ value: 'banana' })} ${text({ value: null })} ${text({ value: 1 })}`);
}
