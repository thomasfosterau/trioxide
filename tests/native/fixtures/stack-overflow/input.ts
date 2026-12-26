// Endless recursion of each kind of function throws a RangeError, after which the program goes on.

let depth = 0;

function direct(count: number): number {
  depth++;
  return direct(count + 1) + 1;
}

class Node {
  constructor(readonly next: Node | null) {}

  get deeper(): number {
    depth++;
    return this.deeper + 1;
  }

  call(list: number[]): number {
    depth++;
    return list.reduce((sum, item) => sum + item + this.call(list), 0);
  }

  toString(): string {
    depth++;
    return `(${this})`;
  }

  static endless(): Node {
    depth++;
    return new Node(Node.endless());
  }
}

function* generate(): Generator<number> {
  depth++;
  yield* generate();
}

async function wait(): Promise<number> {
  depth++;
  return (await wait()) + 1;
}

const table: Record<string, (value: unknown) => unknown> = {
  untyped: (value) => {
    depth++;
    return [table['untyped']!({ value })];
  },
};

/** Has many variables, and still nests as deeply as in Node. */
function wide(count: number, text: string): number {
  const a = `${text}${count}`;
  const b = [count, count + 1, count + 2].map((it) => it * 2);
  const c = { count, a, b };
  const d = new Map([[a, c]]);
  if (count === 0) return b.length;
  const rest = wide(count - 1, text);
  return rest + (d.get(a)?.b[0] ?? 0) - count * 2 + c.a.length - a.length;
}

async function caught(name: string, run: () => unknown): Promise<string> {
  depth = 0;
  try {
    await run();
    return `${name} returned`;
  } catch (error) {
    return `${name} ${(error as Error).name}: ${(error as Error).message} ${depth > 1000}`;
  }
}

export async function main(): Promise<string[]> {
  const node = new Node(null);
  const out = [
    await caught('direct', () => direct(0)),
    await caught('getter', () => node.deeper),
    await caught('callback', () => node.call([1])),
    await caught('text', () => `${node}`),
    await caught('static', () => Node.endless()),
    await caught('generator', () => [...generate()]),
    await caught('async', () => wait()),
    await caught('untyped', () => table['untyped']!(0)),
  ];
  let total = 0;
  for (let round = 0; round < 3; round++) total += wide(2000, 'x');
  // As much is left as before.
  out.push(`${total}`, await caught('again', () => direct(0)));
  return out;
}
