// Functions that are passed to parameters which are only called.

let current = 'none';
const log: string[] = [];

function within<T>(name: string, run: () => T): T {
  const previous = current;
  current = name;
  try {
    return run();
  } finally {
    current = previous;
  }
}

// Passes what it calls on to another function, inside another function.
function twice(run: (count: number) => unknown): unknown[] {
  return [within('first', () => run(1)), within('second', () => run(2))];
}

function each(items: any, visit: (item: any, index: number, extra?: any) => void): void {
  for (let i = 0; i < items.length; i++) visit(items[i], i);
}

// Keeps one of what it gets.
const kept: (() => unknown)[] = [];
function both(keep: () => unknown, call: () => unknown): unknown {
  kept.push(keep);
  return call();
}

function maybe(run?: any): string {
  try {
    return String(run('x'));
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function later(run: () => unknown): () => unknown {
  return () => run();
}

function mapped(items: any[], change: (item: any) => any): any[] {
  return items.map((item) => change(item));
}

function changed(run: any): unknown {
  if (current === 'none') run = () => 'changed';
  return run();
}

function recursive(depth: number, run: (depth: number) => string): string {
  return depth === 0 ? run(0) : recursive(depth - 1, (inner) => `${run(depth)}<${inner}`);
}

class Tree {
  children: Tree[] = [];
  constructor(public name: string) {}
  add(name: string, fill: (tree: Tree) => void): Tree {
    const tree = new Tree(name);
    this.children.push(tree);
    within(name, () => fill(tree));
    return tree;
  }
  walk(visit: (name: string, depth: number) => void, depth = 0): void {
    visit(this.name, depth);
    this.children.forEach((it) => it.walk(visit, depth + 1));
  }
  async load(run: (name: string) => unknown): Promise<unknown> {
    await null;
    return run(this.name);
  }
}

// These pass what they get on.
function through(run: () => unknown): unknown {
  return within('through', run);
}
function deeper(times: number, run: () => unknown): unknown {
  return times > 0 ? deeper(times - 1, run) : through(run);
}
// This one does too, to one that keeps it.
function keeping(run: () => unknown): unknown {
  return both(run, run);
}

class Group {
  children: Group[] = [];
  readonly name: string;
  constructor(name: string) {
    this.name = name;
  }
  add(name: string, fill: (group: Group) => unknown): Group {
    const group = new Group(name);
    this.children.push(group);
    within(name, () => fill(group));
    return group;
  }
  walk(visit: (name: string, depth: number) => void, depth: number): void {
    visit(this.name, depth);
    for (const it of this.children) it.walk(visit, depth + 1);
  }
}

export async function main() {
  const outer = { count: 0 };
  let total = 0;
  // Values that nothing is known of go to the same parameters.
  const unknown: any = JSON.parse('{}');
  if (outer.count === 0) {
    const wrong = [
      () => within('x', unknown.run),
      () => twice(unknown.run),
      () => each([1], unknown.run),
      () => both(unknown.run, unknown.run),
      () => later(unknown.run)(),
      () => mapped([1], unknown.run),
      () => changed(unknown.run),
      () => recursive(1, unknown.run),
      () => new Tree('x').add('y', unknown.run),
      () => new Tree('x').walk(unknown.run),
    ];
    for (const it of wrong) {
      try {
        console.log(it());
      } catch (error) {
        console.log((error as Error).message, current);
      }
    }
    kept.length = 0;
  }
  console.log(within('a', () => `${current} ${outer.count}`), current);
  console.log(
    within('b', () => {
      total += 5;
      outer.count++;
      return within('c', () => [current, total, outer.count].join());
    }),
  );
  const untyped: any = JSON.parse('{"run": 1, "items": [3, 4, 5]}');
  console.log(twice((count) => count * 10 + total));
  console.log(twice(function (count) { return [count, current].join(); }));
  console.log(twice(log.push.bind(log) as any), log.join());
  each(untyped.items, (item, index, extra) => {
    if (item === 4) return;
    total += item * index;
    log.push(`${item}${extra}`);
  });
  each('ab', (item, ...rest: any[]) => log.push(item + rest.length));
  each([[1, 2], [3]], ([first, second = 'none']) => log.push(`${first} ${second}`));
  console.log(total, log.join());

  for (const name of ['p', 'q']) both(() => `${name}${total}`, () => log.push(name));
  total = 1;
  console.log(kept.map((it) => it()).join(), log.length);

  console.log(maybe((it: any) => it + 1), maybe(), maybe(untyped.run), maybe(() => { throw new TypeError('t'); }));
  console.log(later(() => total)(), mapped([1, 2], (it) => it * 2 + total), changed(() => 'as is'));
  console.log(recursive(3, (depth) => `${depth}`));
  try {
    within('failing', () => {
      untyped.missing.name;
    });
  } catch (error) {
    console.log((error as Error).message, current);
  }

  const tree = new Tree('root');
  const made = tree.add('left', (left) => {
    left.add('deep', (deep) => log.push(`${deep.name} ${current}`));
    log.push(current);
  });
  (tree as any).add('right', (right: any) => right.add('last', () => {}));
  const names: string[] = [];
  tree.walk((name, depth) => names.push('-'.repeat(depth) + name));
  console.log(names.join(), made.children.length, log.slice(-2).join());
  console.log(await tree.load((name) => name + total));

  console.log(through(() => `${current} ${total}`), deeper(3, () => `${current} ${++total}`), total);
  console.log(keeping(() => `${current} ${total++}`), kept.pop()!(), total);
  const group = new Group('group');
  const inside = group.add('one', (one) => {
    one.add('two', (two) => log.push(`${two.name} ${current} ${total}`));
    one.add('three', () => total++);
  });
  let deepest = 0;
  group.walk((name, depth) => {
    deepest = Math.max(deepest, depth);
    names.push(`${depth}${name}`);
  }, 0);
  console.log(names.join(), deepest, inside.children.length, log.at(-1), total);

  // The same function by its variable and as an argument.
  const shared = () => current;
  console.log(within('shared', shared), shared());

  // One that ends the function around it, and one that uses its `this`.
  const found = (() => {
    let result;
    each([1, 2, 3], (it) => { if (it > 1) result ??= it; });
    return result;
  })();
  console.log(found, within('this', function (this: any) { return this === undefined; }));
  // One that keeps itself running and lets nothing out of the stack.
  let depth = 0;
  const dive = (): number => within('deep', () => (depth++ < 50 ? dive() : depth));
  console.log(dive());
  const overflow = (): any => within('over', () => overflow());
  try {
    overflow();
  } catch (error) {
    console.log((error as Error).name, current);
  }
}
