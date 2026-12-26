// Properties whose names are Strings that the program makes, reads from objects or has as literals.
const parse = (text: string): any => JSON.parse(text);
const words = "alpha beta gamma delta missing".split(" ");
const literals: string[] = ["alpha", "beta", "toString", "length", "1", "01", "4294967295", ""];

function inherited() {
  const base = parse('{"alpha":1,"shared":2}');
  const object = Object.create(base);
  object.beta = 3;
  for (const key of [...words, ...literals, "shared"]) {
    console.log(key, typeof object[key], key in object, Object.hasOwn(object, key), object.hasOwnProperty(key));
  }
  object.alpha = "own";
  for (const key of words) console.log(key, object[key], base[key]);
}

function exotic() {
  const values: any[] = [
    ["a", "b"], "text", () => 1, new Uint8Array(2), new Proxy({ alpha: 1 }, {
      get: (_, key) => `get ${String(key)}`,
      has: (_, key) => key === "beta",
      getOwnPropertyDescriptor: (_, key) => key === "alpha" ? { value: 1, configurable: true, enumerable: true, writable: true } : undefined,
    }), 5, true, class { static alpha = 1; },
  ];
  for (const value of values) {
    for (const key of ["length", "1", "2", "alpha", "beta", "name", "-0", "1.5"]) {
      const isIn = Object(value) === value ? key in value : "-";
      console.log(typeof value, key, typeof value[key], isIn, Object.hasOwn(value, key));
    }
  }
  const instance = Object.create(values[0]);
  console.log(instance[words[4]!], instance["1"], "1" in instance, "length" in instance, Object.hasOwn(instance, "length"));
}

// Getters and proxies that change what they were found through.
function changing() {
  const key = words[0]!;
  const object: any = {};
  Object.setPrototypeOf(object, {
    get [key]() {
      Object.setPrototypeOf(object, null);
      return [key, key in object, Object.keys(this).length];
    },
  });
  console.log(object[key], object[key]);
  const over = Object.create(new Proxy({}, {
    get(_, name) { Object.setPrototypeOf(over, { found: String(name) }); return over.found; },
    has(_, name) { Object.setPrototypeOf(over, { found: String(name) }); return true; },
  }));
  console.log(words[1]! in over, over[words[1]!], over.found);
}

function loops() {
  const symbol = Symbol("symbol");
  const object: any = { alpha: 1, beta: 2, [symbol]: 3, gamma: 4, delta: 5 };
  const seen: string[] = [];
  for (const key in object) {
    seen.push(key + object[key]);
    if (key === "alpha") { delete object.beta; object.later = 6; }
  }
  console.log(seen.join(), Object.keys(object).join());

  const hidden: any = { a: 1, b: 2, c: 3 };
  Object.defineProperty(hidden, "b", { enumerable: false });
  for (const key in hidden) console.log("hidden", key);

  const mixed: any = { z: 1, 10: 2, y: 3, 2: 4 };
  for (const key in mixed) console.log("mixed", key, mixed[key]);
  mixed.z = { nested: true };
  for (const key in Object.create(mixed, { own: { value: 1, enumerable: true }, y: { value: 2 } })) console.log("chain", key);

  const replaced: any = { a: 1, b: 2 };
  for (const key in replaced) {
    console.log("replaced", key);
    delete replaced.b;
    Object.setPrototypeOf(replaced, { b: 3 });
  }
  for (const key in "hi") console.log("text", key);
  for (const key in [5, , 6]) console.log("list", key);
  for (const key in () => 1) console.log("function", key);
  for (const key in null as any) console.log("null", key);
}

// So many names that unused ones are forgotten.
function many() {
  const kept: any = {};
  let sum = 0;
  for (let i = 0; i < 6000; i++) {
    const object: any = {};
    object["name" + i] = i;
    if (i % 500 === 0) kept["name" + i] = i;
    sum += object["name" + i];
  }
  const long = "long ".repeat(40);
  kept[long] = 1;
  kept[long.slice(5)] = 2;
  console.log(sum, Object.keys(kept).length, kept["long ".repeat(40)], kept["long ".repeat(39)], kept.name5500);
  let name = "";
  for (const letter of ["a", "b", "c"]) { name += letter; kept[name] = name.length; name += "-"; }
  console.log(kept.a, kept["a-b"], kept["a-b-c"], name);
}

function writes() {
  const object = parse('{"alpha":1}');
  for (const key of words) object[key] = key.length;
  const frozen: any = Object.freeze({ alpha: 1 });
  for (const key of words.slice(0, 2)) {
    try { frozen[key] = 2; } catch (error) { console.log((error as Error).name); }
  }
  object["__proto__"] = { fromProto: 1 };
  console.log(JSON.stringify(object), object[["from", "Proto"].join("")]);
}

export function main() {
  inherited();
  exotic();
  changing();
  loops();
  many();
  writes();
}
