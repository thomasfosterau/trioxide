// Classes that bind methods to their instances.

class Emitter<T> {
  protected listeners = new Set<(value: T) => void>();
  #emitted = 0;

  constructor() {
    this.subscribe = this.subscribe.bind(this);
  }

  subscribe(listener: (value: T) => void): () => void {
    this.listeners.add(listener);
    this.added();
    return () => {
      this.listeners.delete(listener);
    };
  }

  emit(value: T): number {
    this.#emitted++;
    for (const listener of this.listeners) listener(value);
    return this.#emitted;
  }

  protected added(): void {}
}

class Focus extends Emitter<boolean> {
  #focused?: boolean;
  #changes = 0;
  readonly setup: () => string;

  constructor(private label: string) {
    super();
    this.setup = this.describe.bind(this);
  }

  protected override added(): void {
    this.#changes += this.listeners.size;
  }

  set(focused: boolean): void {
    if (this.#focused === focused) return;
    this.#focused = focused;
    this.emit(focused);
  }

  describe(): string {
    return `${this.label} ${this.#focused} ${this.#changes}`;
  }
}

class Clicker {
  private count = 0;
  private handlers: ((by: number, note?: string) => string)[] = [];
  #total = 0;

  start(): void {
    this.handlers.push(this.add.bind(this), this.#note.bind(this));
  }

  add(by: number, note?: string): string {
    this.count += by;
    return `${this.count} ${note}`;
  }

  #note(by: number): string {
    this.#total += by * 10;
    return `note ${this.#total}`;
  }

  click(by: number): string[] {
    return this.handlers.map((handler) => handler(by, "clicked"));
  }

  *walk(): Generator<number> {
    yield this.count;
  }
}

// These have objects: what they bind is seen, or changed.
class Shown {
  handler: Function;
  constructor() {
    this.handler = this.run.bind(this);
    this.keep = this.keep.bind(this);
  }
  run(a: number, b?: number): number {
    return a + (b ?? 0);
  }
  keep(): number {
    return 1;
  }
}
class Swapped {
  constructor(private name: string) {}
  who(): string {
    return `I am ${this.name}`;
  }
  bound(): () => string {
    return this.who.bind(this);
  }
}

class Ticker {
  ticks = 0;
  schedule(): () => string {
    return this.tick.bind(this);
  }
  tick(): string {
    return `ticked ${++this.ticks}`;
  }
}
class Quick extends Ticker {
  override tick = (): string => `quick ${++this.ticks}`;
}
export function main(): void {
  const focus = new Focus("window");
  const seen: string[] = [];
  const stop = focus.subscribe((value) => seen.push(`first ${value}`));
  focus.subscribe((value) => seen.push(`second ${value}`));
  focus.set(true);
  focus.set(true);
  stop();
  focus.set(false);
  console.log(seen.join(", "), focus.setup());

  const clicker = new Clicker();
  clicker.start();
  console.log(clicker.click(2), clicker.click(5), [...clicker.walk()]);

  const shown = new Shown();
  console.log(shown, shown.handler.name, shown.handler.length, shown.handler(1, 2));
  console.log(Object.keys(shown), Object.hasOwn(shown, "keep"), shown.keep());

  const swapped = new Swapped("one");
  const before = swapped.bound();
  swapped.who = () => "someone else";
  console.log(before(), swapped.bound()(), swapped.who());

  const quick = new Quick();
  console.log(new Ticker().schedule()(), quick.schedule()(), quick.schedule()(), quick);
}
