// Functions that are kept in variables, fields, lists and maps, or passed on.

interface Point {
  x: number;
  y: number;
}

type Listener = (point: Point, count: number) => void;

class Hub {
  private listeners: Listener[] = [];
  private byName = new Map<string, Listener[]>();
  onEmpty?: () => void;

  subscribe(listener: Listener): () => boolean {
    this.listeners.push(listener);
    return () => {
      const index = this.listeners.indexOf(listener);
      if (index < 0) return false;
      this.listeners.splice(index, 1);
      if (this.listeners.length === 0) this.onEmpty?.();
      return true;
    };
  }

  named(name: string, listener: Listener): void {
    const list = this.byName.get(name) ?? [];
    list.push(listener);
    this.byName.set(name, list);
  }

  emit(point: Point): number {
    let count = 0;
    for (const listener of this.listeners.slice()) listener(point, ++count);
    for (const listener of this.byName.get('late') ?? []) listener(point, -1);
    return count;
  }
}

function listeners(): string {
  const log: string[] = [];
  const hub = new Hub();
  hub.onEmpty = () => {
    log.push('empty');
  };
  let sum = 0;
  const stopSum = hub.subscribe(({ x, y }) => {
    sum += x * y;
  });
  const stopLog = hub.subscribe((point, count) => {
    log.push(`${count}: ${point.x},${point.y}`);
    point.x++;
  });
  // Stops itself while it is called.
  let stop: (() => boolean) | undefined;
  stop = hub.subscribe(() => {
    log.push(`once ${stop?.()}`);
  });
  hub.named('late', (point, count) => log.push(`late ${point.x} ${count}`));
  log.push(String(hub.emit({ x: 2, y: 3 })), String(hub.emit({ x: 4, y: 5 })));
  log.push(`${stop()} ${stopSum()} ${stopSum()} ${stopLog()}`);
  log.push(String(hub.emit({ x: 6, y: 7 })), String(sum));
  return log.join('; ');
}

// A function that uses the variable it is about to be the value of.
function once(): string[] {
  const waiting: (() => void)[] = [];
  const log: string[] = [];
  const wait = (then: () => void) => {
    waiting.push(then);
    return () => waiting.length;
  };
  const left = wait(() => log.push(`left ${left()}`));
  try {
    const early = ((then: () => void) => {
      then();
      return () => 1;
    })(() => log.push(`early ${early()}`));
  } catch (error) {
    log.push(String(error));
  }
  for (const then of waiting) then();
  return log;
}

type Operation = (a: number, b: number) => number;

function operations(): number[] {
  const table = new Map<string, Operation>([
    ['add', (a, b) => a + b],
    ['subtract', (a, b) => a - b],
    ['first', a => a],
    ['three', () => 3],
  ]);
  const results: number[] = [];
  for (const [, operation] of table) results.push(operation(10, 4));
  const add = table.get('add');
  if (add) results.push(add(1, 2));
  const chosen = table.get('missing') ?? table.get('subtract')!;
  results.push(chosen(1, 2));
  return results;
}

function compose(...sizes: number[]): number {
  let run = (value: number) => value;
  for (const size of sizes) {
    const inner = run;
    run = value => inner(value * size + 1);
  }
  return run(1);
}

interface Task {
  name: string;
  run: (depth: number) => string;
  next: Task | null;
}

function tasks(): string {
  const last: Task = { name: 'last', run: depth => `end at ${depth}`, next: null };
  const first: Task = {
    name: 'first',
    // A cycle through what it captures.
    run: depth => `${first.name} ${depth} ${first.next ? first.next.run(depth + 1) : 'alone'}`,
    next: last,
  };
  const before = first.run(0);
  first.next = null;
  return `${before} ${first.run(5)}`;
}

function optional(seen: string[], done?: (total: number) => void): void {
  seen.push('ran');
  done?.(seen.length);
  if (done) done(-1);
  done && done(-2);
}

function counter(start: number): { next: () => number; reset: (to?: number) => void } {
  let value = start;
  return {
    next: () => value++,
    reset: to => {
      value = to ?? start;
    },
  };
}

function counters(): number[] {
  const a = counter(1);
  const b = counter(10);
  const seen = [a.next(), a.next(), b.next()];
  a.reset();
  b.reset(20);
  seen.push(a.next(), b.next());
  return seen;
}

function same(): boolean[] {
  const make = () => () => 1;
  const [a, b] = [make(), make()];
  const again = a;
  return [a === b, a === again, a !== b, a() === b()];
}

function throwing(): string[] {
  const seen: string[] = [];
  const note = (name: string) => {
    seen.push(name);
    return name.length;
  };
  const handlers = new Map<string, (value: number) => number>();
  handlers.set('bad', value => {
    if (value > 2) throw new RangeError(`bad ${value}`);
    return value;
  });
  const call = (name: string) => {
    const handler = handlers.get(name);
    try {
      seen.push(String(handler!(note(name))));
    } catch (error) {
      seen.push(String(error));
    }
  };
  call('bad');
  call('b');
  // What is passed is evaluated before the missing function is called.
  call('none');
  return seen;
}

function recursion(): string {
  const visit = (depth: number, then: (depth: number) => number): number =>
    depth === 0 ? then(depth) : visit(depth - 1, inner => then(inner) + depth);
  let endless: (() => number) | null = null;
  endless = () => endless!() + 1;
  try {
    return String(endless());
  } catch (error) {
    return `${visit(5, depth => depth + 100)} ${(error as Error).name}`;
  }
}

function defaults(): string[] {
  const seen: string[] = [];
  const text = (prefix: string, value?: string | number) => {
    seen.push(`${prefix}${value}`);
  };
  const list: ((prefix: string, value?: string | number) => void)[] = [text, p => seen.push(p)];
  for (const each of list) {
    each('a');
    each('b', 'c');
    each('d', 1);
  }
  return seen;
}

// These need their objects.
function objects(): unknown[] {
  const named = (value: number) => value;
  const other = function (this: { factor: number }, value: number) {
    return this.factor * value;
  };
  return [named.name, named.length, other.call({ factor: 3 }, 4), typeof named];
}

function assigned(): number {
  const queue: ((value: number, scale: number) => number)[] = [];
  queue.push((value, scale) => {
    value = value * scale;
    const later = () => value++;
    later();
    return value;
  });
  queue.push(value => value);
  let total = 0;
  while (queue.length > 0) total += queue.shift()!(3, 2);
  return total;
}

export function main(): void {
  console.log(listeners());
  console.log(once().join('; '));
  console.log(operations().join(' '));
  console.log(compose(2, 3, 4));
  console.log(tasks());
  const seen: string[] = [];
  optional(seen);
  optional(seen, total => seen.push(`done ${total}`));
  console.log(seen.join(' '));
  console.log(counters().join(' '), same().join(' '));
  console.log(throwing().join('; '));
  console.log(recursion());
  console.log(defaults().join(' '));
  console.log(objects());
  console.log(assigned());
}
