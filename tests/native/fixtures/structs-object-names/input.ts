// Goes through the names of objects that untyped code made.
const made = (json: string): any => JSON.parse(json);

function loops(props: any): string {
  let out = "";
  for (const key of Object.keys(props)) {
    out += `${key}=${props[key]};`;
  }
  return out;
}

function changing(props: any): string {
  const seen: string[] = [];
  for (const key of Object.keys(props)) {
    seen.push(key);
    delete props[key];
    props[`${key}!`] = 1;
  }
  return `${seen.join()} ${Object.keys(props).join()}`;
}

function leaving(props: any, wanted: string): string {
  outer: for (const key of Object.keys(props)) {
    for (const other of Object.keys(props)) {
      if (other === wanted) continue outer;
      if (key === wanted) break outer;
    }
    return `kept ${key}`;
  }
  return "left";
}

function each(props: any): number {
  let total = 0;
  Object.keys(props).forEach((key) => {
    if (key === "b") return;
    total += Number(props[key]);
  });
  Object.keys(props).forEach((key, index) => {
    total += index * key.length;
  });
  Object.keys(props).forEach((key, _, all) => {
    total += all.length * key.length;
  });
  Object.keys(props).forEach(() => {
    total += 100;
  });
  return total;
}

function chains(props: any): unknown[] {
  const doubled = Object.keys(props).map((key) => key + key);
  const kept = Object.keys(props).filter((key) => props[key] > 1).map((key) => key.toUpperCase());
  const total = Object.keys(props).reduce((sum, key) => sum + props[key], 0);
  const joined = Object.keys(props).map((key) => `${key}:${props[key]}`).join("&");
  const some = Object.keys(props).some((key) => props[key] === 2);
  const every = Object.keys(props).every((key) => props[key] === 2);
  const found = Object.keys(props).find((key) => props[key] === 2);
  const index = Object.keys(props).findIndex((key) => props[key] === 2);
  const has = Object.keys(props).includes("b");
  const unseeded = Object.keys(props).reduce((all, key) => key + all);
  return [doubled, kept, total, joined, some, every, found, index, has, unseeded];
}

function closures(props: any): string {
  const later: (() => string)[] = [];
  for (let key of Object.keys(props)) {
    later.push(() => key);
    key += "?";
  }
  return later.map((it) => it()).join();
}

function places(props: any): unknown[] {
  const [first, , third = "none"] = Object.keys(props);
  const [, ...rest] = Object.keys(props);
  const keys = Object.keys(props);
  return [
    first, third, rest, Object.keys(props)[0], Object.keys(props)[7], Object.keys(props).at(-1),
    Object.keys(props).length, keys.length,
  ];
}

function parts(text: string): unknown[] {
  const numbers = text.split(",").map((it) => it.trim()).filter((it) => it !== "").map(Number);
  let longest = 0;
  text.split(",").forEach((it) => {
    longest = Math.max(longest, it.length);
  });
  const total = text.split(",").reduce((sum, it) => sum + Number(it), 0);
  return [numbers, longest, total];
}

function* named(props: any): Generator<string> {
  for (const key of Object.keys(props)) yield `<${key}>`;
}

async function waiting(props: any): Promise<string> {
  let out = "";
  for (const key of Object.keys(props)) out += await Promise.resolve(key + props[key]);
  return out;
}

class Named {
  b = 1;
  a = 2;
  #hidden = 3;
  get hidden() {
    return this.#hidden;
  }
}

export async function main(): Promise<void> {
  const kinds: any[] = [
    made('{"a":1,"b":2,"c":3}'),
    made('{"b":1,"2":5,"a":2,"1":6}'),
    made("{}"),
    made("[5,6,7]"),
    "xy",
    12,
    new Named(),
    Object.freeze(made('{"z":1}')),
    Object.defineProperty(made('{"a":1,"b":2}'), "a", { enumerable: false }),
    Object.assign(made('{"a":1}'), { [Symbol("s")]: 1, d: 4 }),
    Object.create({ inherited: 1 }, { own: { value: 1, enumerable: true } }),
    Object.fromEntries(Array.from({ length: 100 }, (_, index) => [`n${index}`, index])),
    new Proxy(made('{"a":1,"b":2}'), {
      ownKeys(target) {
        console.log("ownKeys");
        return Reflect.ownKeys(target).reverse();
      },
    }),
  ];
  for (const kind of kinds) {
    console.log(loops(kind));
    console.log(leaving(kind, "b"), each(kind), closures(kind), places(kind));
  }
  console.log(chains(kinds[0]));
  console.log(chains(kinds[1]));
  console.log(changing(made('{"a":1,"b":2}')), changing(made('{"x":1,"3":2}')));
  for (const nothing of [null, undefined]) {
    try {
      loops(nothing);
    } catch (error) {
      console.log(String(error));
    }
  }
  try {
    chains(made("{}"));
  } catch (error) {
    console.log(String(error));
  }
  console.log(parts("1, 22,,3"), parts(""));
  console.log([...named(kinds[0])]);
  console.log(await waiting(kinds[0]));

  // With names that are known, or a dictionary of them.
  const point = { x: 1, y: 2 };
  for (const key of Object.keys(point)) console.log(key, point[key as "x"]);
  const counts: Record<string, number> = {};
  for (const word of "a b a c".split(" ")) counts[word] = (counts[word] ?? 0) + 1;
  for (const word of Object.keys(counts)) {
    if (counts[word] === 1) delete counts[word];
  }
  Object.keys(counts).forEach((word) => console.log(word, counts[word]));
}
