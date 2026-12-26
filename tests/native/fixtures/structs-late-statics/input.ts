// Without `useDefineForClassFields`, a static field without a value is only there once code
// assigns it. These are the usual ways to have one instance of a class, and to count and cache.
class Settings {
  private static instance?: Settings;
  private static made: number;
  count = 0;
  private constructor(readonly label: string) {}
  static get(): Settings {
    if (!Settings.instance) Settings.instance = new Settings('first');
    return Settings.instance;
  }
  static reset(): void {
    Settings.instance = undefined;
    Settings.made = (Settings.made ?? 0) + 1;
  }
  static get resets(): number | undefined {
    return Settings.made;
  }
  bump(): number {
    return ++this.count;
  }
}

class Pool {
  static shared: Pool;
  static cache?: Map<string, number>;
  free = 3;
  static use(): Pool {
    return (this.shared ??= new Pool());
  }
  static size(text: string): number {
    this.cache ||= new Map();
    let size = this.cache.get(text);
    if (size === undefined) this.cache.set(text, (size = text.length));
    return size + this.cache.size;
  }
  take(): number {
    return --this.free;
  }
}

// Each of these classes has its own once it is assigned, and that of the other before.
class Base {
  static current?: string;
  where(): string | undefined {
    return Base.current;
  }
}
class Derived extends Base {
  static set(value: string): void {
    Derived.current = value;
  }
}

// It is a value too, so what it has can be seen.
class Seen {
  static last?: Seen;
  static note(it: Seen): void {
    Seen.last = it;
  }
  constructor(readonly at: number) {}
}

// Functions have this already, and it can't be assigned.
class Named {
  static calls: number;
  static describe(): string {
    Named.calls = (Named.calls || 0) + 1;
    return `${Named.name} ${Named.length} ${Named.calls}`;
  }
}

class Removed {
  static value?: number;
  static run(): unknown[] {
    Removed.value = 1;
    const seen: unknown[] = [Removed.value];
    delete Removed.value;
    seen.push(Removed.value, 'value' in Removed);
    return seen;
  }
}

export function main(): void {
  console.log(Settings.resets, Settings.get().bump(), Settings.get().bump(), Settings.get().label);
  Settings.reset();
  console.log(Settings.get().bump(), Settings.resets);
  console.log(Pool.shared, Pool.use().take(), Pool.use().take(), Pool.shared.free);
  console.log(Pool.size('abc'), Pool.size('de'), Pool.size('abc'));

  const derived = new Derived();
  console.log(Derived.current, derived.where());
  Base.current = 'base';
  console.log(Derived.current, derived.where());
  Derived.set('derived');
  console.log(Derived.current, Base.current, derived.where());

  const classes = [Seen];
  console.log(Object.keys(classes[0]).includes('last'));
  Seen.note(new Seen(4));
  console.log(Object.keys(classes[0]).includes('last'), Seen.last?.at);
  console.log(Named.describe(), Named.describe(), Removed.run());
}
