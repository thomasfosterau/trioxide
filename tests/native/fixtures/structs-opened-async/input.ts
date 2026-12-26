// Fields that hold functions, and async methods and generators, of instances that code which
// doesn't know them has too.
type Listener = (online: boolean) => void;
class Manager {
  #online = true;
  #cleanup?: () => void;
  #setup: (set: Listener) => (() => void) | undefined;
  public notify: Listener | undefined;
  log: string[] = [];
  constructor() {
    this.#setup = (set) => { set(false); return () => { this.log.push('clean'); }; };
  }
  start(): void { this.#cleanup?.(); this.#cleanup = this.#setup(this.set.bind(this)); }
  stop(): void { this.#cleanup?.(); this.#cleanup = undefined; this.notify!(this.#online); }
  replace(setup: (set: Listener) => (() => void) | undefined): void { this.#setup = setup; this.start(); }
  receiver(): boolean {
    this.replace(function (this: unknown) { return self.push(this) > 9 ? () => {} : undefined; });
    return self[self.length - 1] === this;
  }
  set(online: boolean): void { this.#online = online; this.notify?.(online); }
  isOnline(): boolean { return this.#online; }
}
const self: unknown[] = [];
class Loader {
  loads = 0;
  name: string;
  constructor(name: string) { this.name = name; }
  async load(id: number): Promise<string> { await null; this.loads++; if (id < 0) throw new Error('no ' + id); return `${this.name}${id}`; }
  async next(): Promise<Loader> { return new Loader(this.name + '+'); }
  *ids(count: number): Generator<number, string> { for (let i = 0; i < count; i++) yield i * this.loads; return 'end'; }
  async *stream(count: number): AsyncGenerator<string> { for (const id of this.ids(count)) yield await this.load(id); }
}
export async function main(): Promise<void> {
  const manager = new Manager();
  const unknown: any = JSON.parse('[]');
  unknown.push(manager);
  manager.start(); manager.start();
  unknown[0].notify = (it: boolean) => { manager.log.push(String(it)); };
  manager.start(); manager.stop(); unknown[0].stop();
  console.log(manager.isOnline(), manager.log.join(), Object.keys(unknown[0]).join(), manager.receiver());
  const loader = new Loader('a');
  unknown.push(loader);
  console.log(await loader.load(1), await unknown[1].load(2), loader.loads);
  const following = await loader.next();
  const other = loader.next();
  console.log(following.name, (await other).name, await unknown[1].next(), other instanceof Promise);
  try { await unknown[1].load(-1); } catch (error) { console.log((error as Error).message); }
  console.log([...loader.ids(3)].join(), [...unknown[1].ids(2)].join(), loader.ids(1).next().value);
  for await (const it of unknown[1].stream(3)) console.log(it);
  for await (const it of loader.stream(2)) console.log(it);
}
