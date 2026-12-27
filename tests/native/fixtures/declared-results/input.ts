// What functions are declared to return, where nothing proves it.

const table: any = JSON.parse('{"a":"one","b":2,"c":true,"d":{"a":"deep"}}');

function text(key: string): string {
  return table[key];
}

const count = (key: string): number => {
  return table[key];
};

function flag(key: string): boolean | undefined {
  if (key === "none") return;
  return table[key];
}

/** Recursive, with results that come from anywhere. */
function render(value: any): string {
  if (typeof value === "object") {
    const parts = Object.keys(value).map((key) => `${key}:${render(value[key])}`);
    return `{${parts.join(",")}}`;
  }
  const written: any = { it: String(value) };
  return written.it;
}

class Store {
  constructor(private values: any) {}
  get size(): number {
    return this.values.size;
  }
  read(key: string): string {
    return this.values[key];
  }
  static first(list: any): string {
    return list[0];
  }
}

// The program knows better than what these say.
function nullable(key: string): string {
  return table[key] ?? (null as any);
}
function compared(key: string): string {
  return table[key] === undefined ? table.nothing ?? JSON.parse("null") : table[key];
}
function timer(): number {
  return setTimeout(() => {}, 0) as unknown as number;
}

function overloaded(value: string): string;
function overloaded(value: number): number;
function overloaded(value: any): any {
  return value;
}

export function main() {
  const a = text("a");
  console.log(a.length, a + "!", text("missing"), typeof text("missing"), [text("a")], `${text("a")}`);
  console.log(count("b") + 1, count("missing") + 1, typeof count("b"), count("b") === 2);
  console.log(flag("c"), flag("none"), flag("missing"), flag("c") ? "yes" : "no");
  console.log(render(table), render(null === null ? 5 : ""), render({}));
  const store = new Store({ size: 3, name: "n" });
  console.log(store.size * 2, store.read("name").toUpperCase(), store.read("none"), Store.first(["x"]).length);
  console.log(nullable("a"), nullable("zz"), compared("a"), compared("zz") === null);
  clearTimeout(timer());
  console.log(overloaded("s"), overloaded(3) + 1);
  console.log(text("a").isWellFormed(), "\ud800".concat(text("a")).isWellFormed(), "é𝒳".isWellFormed());
  const pick: (key: string) => string = text;
  console.log(["a", "missing"].map(pick), ["a"].map((it) => text(it)).join());
  try {
    console.log(text("nope").length);
  } catch (error) {
    console.log((error as Error).message);
  }
}
