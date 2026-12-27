// Classes whose methods take the name of an event, with listeners of another type for each.

type Listener<T> = (value: T) => void;

class Emitter<Events extends Record<string, unknown>> {
  private listeners: { [K in keyof Events]?: Listener<Events[K]>[] } = {};
  on<K extends keyof Events>(name: K, listener: Listener<Events[K]>): () => void {
    (this.listeners[name] ??= []).push(listener);
    return () => {
      this.listeners[name] = this.listeners[name]?.filter((it) => it !== listener);
    };
  }
  once<K extends keyof Events>(name: K, listener: Listener<Events[K]>): void {
    const off = this.on(name, (value) => {
      off();
      listener(value);
    });
  }
  emit<K extends keyof Events>(name: K, value: Events[K]): boolean {
    const all = this.listeners[name];
    if (!all) return false;
    for (const it of all) it(value);
    return all.length > 0;
  }
  names(): string[] {
    return Object.keys(this.listeners);
  }
}

type Drawing = { move: { x: number; y: number }; say: string; "with space": number; end: undefined };

// Names that the program calculates.
class Loose {
  private seen: Record<string, number> = {};
  count(name: string): number {
    this.seen[name] = (this.seen[name] ?? 0) + 1;
    return this.seen[name];
  }
}

// Two fields, names of numbers, and a name that only one call has.
class Settings<T extends object> {
  #values: Partial<T> = {};
  private changes: { [K in keyof T]?: number } = {};
  set<K extends keyof T>(key: K, value: T[K]): this {
    if (this.#values[key] !== value) {
      this.#values[key] = value;
      this.changes[key] = (this.changes[key] ?? 0) + 1;
    }
    return this;
  }
  get<K extends keyof T>(key: K, otherwise: T[K]): T[K] {
    return this.#values[key] ?? otherwise;
  }
  changed(key: keyof T): string {
    return `${String(key)}:${this.changes[key] ?? 0}`;
  }
}

export function main(): void {
  const drawing = new Emitter<Drawing>();
  let sum = 0;
  let text = "";
  const off = drawing.on("move", (it) => {
    sum += it.x * it.y;
  });
  drawing.on("move", ({ x }) => {
    sum -= x;
  });
  drawing.on("say", (it) => {
    text += it[0];
  });
  drawing.once("say", (it) => {
    text += `(${it})`;
  });
  for (let i = 0; i < 20; i++) {
    drawing.emit("move", { x: i, y: i + 1 });
    if (i % 5 === 0) drawing.emit("say", `hi${i}`);
  }
  off();
  console.log(drawing.emit("move", { x: 1, y: 1 }), drawing.emit("end", undefined), sum, text);
  console.log(drawing.names().join());
  drawing.on("with space", (it) => console.log("space", it));
  drawing.emit("with space", 4);
  console.log(drawing.names().join());

  const other = new Emitter<{ move: string }>();
  other.on("move", (it) => console.log("another", it.toUpperCase()));
  other.emit("move", "text");

  const loose = new Loose();
  for (const it of ["a", "b", "a"]) console.log(it, loose.count(it));
  console.log(loose.count("a"));

  const settings = new Settings<{ width: number; title: string; tags: string[] }>();
  settings.set("width", 3).set("title", "one").set("title", "two").set("title", "two");
  settings.set("tags", ["x"]).set("width", settings.get("width", 0) + 1);
  console.log(settings.get("width", 9), settings.get("title", "none"), settings.get("tags", []));
  console.log(settings.changed("width"), settings.changed("title"), settings.changed("tags"));
  console.log(new Settings<{ a: number }>().get("a", 5));
}
