// Things that keep, wrap, call back and change instances.
class Task {
  id: number;
  done = false;
  callback: (task: Task) => void;
  #log: string[] = [];
  constructor(id: number, callback: (task: Task) => void) { this.id = id; this.callback = callback; }
  run(times: number): string {
    for (let i = 0; i < times; i++) this.#log.push(`${this.id}:${i}`);
    this.callback(this);
    this.done = true;
    return this.#log.join();
  }
  toString(): string { return `Task ${this.id}`; }
  toJSON(): unknown { return { task: this.id, log: this.#log }; }
}
class Frozen {
  readonly name: string;
  readonly size: number;
  constructor(name: string, size: number) { this.name = name; this.size = size; Object.freeze(this); }
  grow(by: number): Frozen { return new Frozen(this.name + '+', this.size + by); }
}
class Settings {
  retries = 3;
  verbose = false;
  title: string | undefined;
  constructor(options: Record<string, unknown>) { Object.assign(this, options); }
  show(): string { return `${this.retries} ${this.verbose} ${this.title}`; }
}
class Node2 {
  value: string;
  next: Node2 | undefined;
  constructor(value: string) { this.value = value; }
  link(next: Node2): Node2 { this.next = next; return next; }
}
function apply(target: any, name: string, ...rest: unknown[]): unknown { return target[name](...rest); }
function mutate(target: any): void { target.done = 'maybe'; target.id++; }
async function later(it: Frozen): Promise<Frozen> { await null; return it.grow(1); }
export function main(): void {
  const seen: unknown[] = [];
  const task = new Task(7, (it) => { seen.push(it); });
  console.log(task.run(2), apply(task, 'run', 1));
  console.log(seen.length, seen[0] === task, seen[0] === seen[1], String(seen[0]), `${task}`, JSON.stringify(seen));
  mutate(task);
  console.log(task.id, task.done);
  const frozen = new Frozen('a', 1);
  const all: any[] = [frozen, frozen.grow(2)];
  console.log(all.map((it) => it.size), Object.isFrozen(frozen), Object.isFrozen(all[1]));
  try { all[0].size = 5; } catch (error) { console.log((error as Error).message); }
  console.log(frozen.size, all[1].grow(1).name);
  const settings = new Settings({ retries: 5, title: 'x' });
  console.log(settings.show(), new Settings({}).show(), new Settings({ verbose: true, title: undefined }).show());
  const first = new Node2('a');
  first.link(new Node2('b')).link(first);
  const names: string[] = [];
  let at: any = first;
  for (let i = 0; i < 5; i++) { names.push(at.value); at = at.next; }
  console.log(names.join(), at === first.next);
  console.log(first);
  const clone: any = structuredClone(frozen);
  console.log(clone.name, clone instanceof Frozen, (frozen as unknown) instanceof Frozen, seen[0] instanceof Frozen);
  later(frozen).then((it) => console.log(it.name, it.size));
  const { value, next } = first as any;
  console.log(value, next.value);
  const spread = [...[frozen, 'z'] as any[]];
  console.log(spread.length, typeof spread[0], Array.isArray(spread[0]));
  const proxy = new Proxy({ name: 'n', size: 9, frozen } as any, { get: (target, key) => key === 'name' ? 'proxy' : Reflect.get(target, key) });
  console.log(proxy.name, proxy.size);
  const symbol = Symbol('tag');
  (first as any)[symbol] = 1;
  console.log(Object.getOwnPropertySymbols(first).length, (at as any).next?.value);
  console.log(Object.getOwnPropertyDescriptor(first, 'value'), Object.keys(Object.getOwnPropertyDescriptors(task)));
}
