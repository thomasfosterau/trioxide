// Variables that hold an instance wherever they are used, as code uses a private name on them.

type Context = { parent: Context | null; depth: number; of: Part | null; isOpen: boolean };

let context: Context | null = null;

function inContext<T>(next: Context | null, run: () => T): T {
  const previous = context;
  context = next;
  try {
    return run();
  } finally {
    context = previous;
  }
}

class Part {
  #items: any[] = [];
  #guard: { failed: (part: any, error: unknown) => void; context: Context | null } | null = null;
  #isTitle = false;
  #parent: Part | undefined;
  local: { size: number; name: string };
  kind: string;

  constructor(parent?: Part) {
    this.#parent = parent;
    this.local = parent ? { ...parent.local } : { size: 0, name: 'top' };
    this.kind = parent ? parent.kind : 'body';
  }

  push(item: any): void {
    this.#items.push(item);
  }

  child(run: (part: any) => void): Part {
    const child = new Part(this);
    this.#items.push(child);
    const parent = context;
    inContext(
      { ...context!, parent, depth: (parent?.depth ?? 0) + 1, of: child, isOpen: context?.isOpen ?? false },
      () => run(child),
    );
    return child;
  }

  guard(props: any, run: (part: any) => void): void {
    const child = new Part(this);
    this.#items.push(child);
    if (props.failed) child.#guard = { failed: props.failed, context };
    run(child);
  }

  title(text: string): void {
    const title = new Part(this);
    title.#isTitle = true;
    title.#items.push(text);
    this.#items.push(title);
  }

  // The part goes on to code that takes anything.
  entitled(run: any, seen: any[]): void {
    this.child((part) => {
      part.#isTitle = true;
      seen.push(part, seen.length ? part : 'first');
      seen.push({ part }.part === part);
      return run(part);
    });
  }

  // Takes what untyped code gives it.
  take(other: any): void {
    this.local = other.local;
    this.#items = other.#items.map((item: any) => (item instanceof Part ? item.copy() : item));
    this.kind = other.kind;
  }

  copy(): Part {
    const copy = new Part(this.#parent);
    copy.#guard = this.#guard;
    copy.#isTitle = this.#isTitle;
    copy.take(this);
    return copy;
  }

  async collect(): Promise<string> {
    let all = '';
    for (const item of this.#items) {
      if (typeof item === 'string') all += item;
      else if (typeof item === 'function') item();
      else if (item.#isTitle) all += `<${item.kind} ${item.local.name}>`;
      else if (item.#guard) {
        try {
          all += await item.collect();
        } catch (error) {
          const { context: outer, failed } = item.#guard;
          const instead = new Part(item);
          inContext(outer, () => failed(instead, `${error} ${context?.depth}`));
          all += await instead.collect();
        }
      } else all += `[${item.local.size}${await item.collect()}]`;
    }
    return all;
  }

  // The checks come first, so they decide what a wrong value gives.
  static checked(it: any): string {
    if (!(it instanceof Part)) throw new Error('no part');
    return `${it.#items.length} ${it.kind}`;
  }

  static named(it: any): string {
    if (it.kind !== 'body') throw new Error(`kind ${it.kind}`);
    const kind = it.kind;
    return `${it.#items.length} ${kind}`;
  }

  static noted(it: any, log: string[]): string {
    log.push(String(it.kind));
    return `${it.#items.length} ${it.kind}`;
  }

  static tried(it: any): string {
    try {
      return `${it.#items.length} ${it.kind}`;
    } catch {
      return `not ${it.kind}`;
    }
  }

  static maybe(it: any, isPart: boolean): string {
    if (isPart) it.#isTitle = false;
    const size = isPart && it.#items.length;
    return `${size} ${it.kind}`;
  }

  static called(it: any): string {
    const size = it.#items.length;
    return `${size} ${it(size)} ${new it()} ${it`x`}`;
  }

  static optional(it: any): string {
    const size = it?.#items.length;
    return `${size} ${it === undefined ? 'nothing' : it.kind}`;
  }

  static changed(it: any, other: any): string {
    const size = it.#items.length;
    it = other;
    return `${size} ${it.kind}`;
  }

  static again(it: any, other: any): string {
    const size = it.#items.length;
    var it = other;
    return `${size} ${it.kind}`;
  }

  static each(all: any[]): string {
    let text = '';
    for (const it of all) {
      if (it.kind === 'other') continue;
      text += `${it.#items.length} ${it.kind} ${[1].map(() => it.local.name)};`;
    }
    for (let i = 0, it = all[0]; i < 2; i++, text += it.kind) {
      if (i === 0) continue;
      text += it.#items.length;
    }
    return text;
  }

  static assigned(it: any, value: () => any): string {
    it.#items = value();
    return `${it.kind} ${it.#items.length}`;
  }

  static later(it: any): () => string {
    const read = () => `${it.kind}`;
    const size = () => it.#items.length;
    return () => `${read()} ${size()} ${read()}`;
  }

  static either(it: any, which: number): string {
    switch (which) {
      case 0:
        return `${it.#items.length} ${it.kind}`;
      case 1:
        it = { kind: 'changed' };
      default:
        return `default ${it.kind}`;
    }
  }
}

function failure(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

export async function main() {
  const root = new Part();
  const untyped: any = root;
  untyped.local.size = 4;
  untyped.push('a');
  untyped.title('x');
  untyped.child((part: any) => {
    part.push(`b${context?.depth}${context?.of === part}${context?.isOpen}`);
    part.local.name = 'inner';
    part.guard({ failed: (it: any, error: unknown) => it.push(`failed ${error}`) }, (inner: any) => {
      inner.push('c');
      inner.push(() => {
        throw new Error('no');
      });
    });
    part.guard({}, (inner: any) => inner.push('d'));
    part.child((inner: any) => inner.title('y'));
  });
  const seen: any[] = [];
  untyped.entitled((part: any) => part.push('entitled'), seen);
  untyped.entitled((part: any) => part.push(seen.indexOf(part)), seen);
  console.log(seen.map((it) => (it instanceof Part ? it.local.name : it)).join());
  console.log(await untyped.collect(), context);
  const copy = untyped.copy();
  copy.kind = 'head';
  copy.push('z');
  console.log(await copy.collect(), copy.local === root.local, root.kind);

  const other = { kind: 'other', local: { size: 1, name: 'n' } };
  const values: any[] = [root, copy, other, { kind: 'body' }, 'text', undefined];
  for (const value of values) {
    const log: string[] = [];
    console.log(failure(() => Part.checked(value)));
    console.log(failure(() => Part.named(value)));
    console.log(failure(() => Part.noted(value, log)), log.join());
    console.log(failure(() => Part.tried(value)));
    console.log(failure(() => Part.maybe(value, false)), failure(() => Part.maybe(value, true)));
    console.log(failure(() => Part.optional(value)), failure(() => Part.called(value)));
    console.log(failure(() => Part.changed(value, other)), failure(() => Part.changed(root, value)));
    console.log(failure(() => Part.again(root, value)));
    console.log(failure(() => Part.each([root, other, value])));
    console.log(failure(() => Part.assigned(value, () => [1, 2])));
    console.log(failure(() => Part.later(value)()));
    console.log([0, 1, 2].map((it) => failure(() => Part.either(value, it))).join());
  }
}
