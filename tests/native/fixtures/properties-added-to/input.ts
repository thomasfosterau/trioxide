function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
}

/** As renderers collect what they write: under a name that is only known when it runs. */
function collect(content: any, kind: any, items: any[]): any {
  for (const item of items) {
    content[kind] += item;
  }
  return content;
}

function addToTotal(target: any, more: any): any {
  target.total += more;
  return target.total;
}

const log: string[] = [];
const watched = {
  held: "w",
  get total() {
    log.push("get");
    return this.held;
  },
  set total(value: string) {
    log.push(`set ${value}`);
    this.held = value;
  },
};

class Account {
  total: any = "a";
  readonly kind = "account";
}

class Derived extends Account {
  other = 1;
}

export function main(): void {
  const content = { head: "", body: "" };
  collect(content, "body", ["<p>", "one", 2, "é", "</p>"]);
  collect(content, "head", ["<title>", "日本", "</title>"]);
  console.log(JSON.stringify(content));

  // What the property held before stays as it was where something else has it.
  const parts: any = { total: "start".repeat(5) };
  const before = parts.total;
  addToTotal(parts, "-more");
  const between = parts.total;
  addToTotal(parts, "-and more");
  addToTotal(parts, between);
  console.log(before, between, parts.total);
  addToTotal(parts, parts.total);
  console.log(parts.total.length, parts.total === (parts.total + "x").slice(0, -1));
  const long: any = { total: "" };
  const seen: string[] = [];
  for (let index = 0; index < 300; index++) {
    addToTotal(long, "abcdefghij");
    if (index % 100 === 0) seen.push(long.total);
  }
  const names = { [long.total.slice(0, 20)]: "found" };
  console.log(long.total.length, seen.map((it) => it.length), names["abcdefghij".repeat(2)]);

  const targets: any[] = [
    { total: 1 }, { total: "s" }, { total: null }, { total: undefined }, {}, { total: 1n }, { total: [1, 2] },
    { total: true }, { total: new Date(NaN) }, Object.create({ total: "inherited" }), new Account(), new Derived(),
    new Proxy({ total: "proxied" }, {}), Object.freeze({ total: "frozen" }), Object.seal({ total: "sealed" }),
    Object.defineProperty({}, "total", { value: "fixed" }), Object.preventExtensions({}), watched, [], null,
    undefined, "text", 5, Symbol("s"), new Map(), () => 1, { total: Symbol("t") },
  ];
  for (const more of ["x", 1.5, null, undefined, { toString: () => "object" }, 2n]) {
    for (const target of targets) console.log(attempt(() => addToTotal(target, more)));
  }
  console.log(Object.hasOwn(targets[9], "total"), Object.keys(targets[10]), log.join());

  const symbol = Symbol("key");
  const list: any = ["a", "b"];
  list[symbol] = "s";
  for (const key of ["0", 1, 2, "length", symbol, "-0", { toString: () => "0" }, null]) {
    console.log(attempt(() => collect(list, key, ["+"])[key as any]), list.length);
  }
  for (const target of [null, undefined, "text", 1]) {
    console.log(attempt(() => collect(target, "name", ["+"])), attempt(() => collect(target, symbol, ["+"])));
  }

  const wide: any = {};
  for (let index = 0; index < 100; index++) collect(wide, `key${index % 50}`, [index]);
  console.log(JSON.stringify(wide));
  const tally: any = { a: 0.1, b: -0, c: NaN };
  for (const key of ["a", "b", "c", "a"]) collect(tally, key, [0.2, -0]);
  console.log(tally.a, Object.is(tally.b, 0.2), tally.c);
}
