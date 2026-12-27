// Functions that nothing calls say nothing about the types of what they use. Those that only the
// language or untyped code calls are called.
interface Item { id: number; tags: string[] }
interface Hooks {
  onAdd: (item: Item) => void;
  onRemove: (item: Item) => Item;
  onClear?: (items: Item[]) => void;
}

class List {
  items: Item[] = [];
  constructor(readonly hooks: Hooks) {}
  add(id: number): void {
    const item = { id, tags: [`t${id}`] };
    this.items = [...this.items, item];
    this.hooks.onAdd(item);
  }
}

function typed(): string {
  const seen: Item[] = [];
  let last: Item = { id: 0, tags: [] };
  const list = new List({
    onAdd: (item) => {
      seen.push(item);
    },
    // Never called, so `last` keeps its type.
    onRemove: (item) => {
      last = { ...item, id: item.id + 1 };
      seen.push(item);
      return last;
    },
    onClear: (items) => {
      for (const item of items) seen.push({ ...item, tags: items.flatMap((it) => it.tags) });
    },
  });
  for (let i = 1; i < 5; i++) list.add(i);
  return `${seen.map((it) => it.id + it.tags.join()).join(' ')} ${last.id} ${list.items.length}`;
}

function byOthers(): string {
  const out: string[] = [];
  const handlers = {
    compare: (a: number, b: number) => b - a,
    visit: (value: string) => {
      out.push(value);
    },
    replace: (text: string) => text.toUpperCase(),
    reduce: (sum: number, it: number) => sum + it,
    revive: (key: string, value: unknown) => (key === 'n' ? Number(value) * 2 : value),
    write: (_: string, value: unknown) => (typeof value === 'number' ? `n${value}` : value),
    apply: (...parts: number[]) => parts.length,
    from: (_: unknown, index: number) => index * index,
  };
  out.push([3, 1, 2].sort(handlers.compare).join());
  new Set(['x', 'y']).forEach(handlers.visit);
  new Map([['k', 'v']]).forEach(handlers.visit);
  out.push('a-b'.replace(/[a-z]/g, handlers.replace));
  out.push(String([1, 2, 3].reduce(handlers.reduce, 0)));
  out.push(String(JSON.parse('{"n":4}', handlers.revive).n), JSON.stringify({ n: 4 }, handlers.write));
  out.push(String(handlers.apply.apply(null, [1, 2, 3])), String(handlers.apply.call(null, 1)));
  out.push(Array.from({ length: 3 }, handlers.from).join());
  const bound = handlers.reduce.bind(null, 40);
  out.push(String(bound(2)));
  const object = { toString: () => 'text', valueOf: () => 42 };
  out.push(`${object}`, String(+object));
  const steps = { next: () => ({ done: out.length > 14, value: out.push('step') }) };
  for (const _ of { [Symbol.iterator]: () => steps }) if (out.length > 20) break;
  return out.join(' ');
}

async function later(): Promise<string> {
  const out: string[] = [];
  const tasks: Record<string, (value: string) => void> = {};
  tasks.first = (value) => {
    out.push(`first ${value}`);
  };
  tasks.never = (value) => {
    out.push(`never ${value}`);
  };
  await Promise.resolve('promise').then(tasks.first);
  await new Promise<void>((resolve) => setTimeout(resolve, 1));
  queueMicrotask(() => tasks.first('microtask'));
  await null;
  await Promise.reject(new Error('no')).catch((error: Error) => tasks.first(error.message));
  return out.join(', ');
}

interface Api {
  names: string[];
  get(name: string): number;
}

// Only `move` and `remove`, which nothing calls, call `shift`.
function helper(api: Api) {
  function affected(field: string): string[] {
    const out: string[] = [];
    for (const name of api.names) if (name !== field) out.push(name);
    return out;
  }
  function shift(fields: string[], mode: string) {
    const sorted = mode === 'up' ? fields : [...fields].reverse();
    sorted.forEach((field) => {
      if (api.get(field)) api.names.push(field);
    });
  }
  return {
    move: (field: string) => shift([...affected(field), 'x'], 'up'),
    remove: (field: string) => {
      const fields = affected(field);
      shift(fields, 'down');
    },
    first: (field: string) => affected(field)[0],
  };
}

function helped(): string {
  const it = helper({ names: ['a', 'b'], get: (name) => name.length });
  return `${it.first('a')} ${Object.keys(it).join()}`;
}

/// Makes functions of which some are only called through a union with other values.
function either(flag: boolean): string {
  const maybe: ((n: number) => number) | null = flag ? (n) => n + 1 : null;
  const other: ((n: number) => number) | undefined = flag ? undefined : (n) => n - 1;
  const list: (((n: number) => number) | undefined)[] = [maybe ?? undefined, other];
  return list.map((it) => it?.(10) ?? 'none').join();
}

export async function main(): Promise<string> {
  return [typed(), helped(), byOthers(), await later(), either(true), either(false)].join('\n');
}
