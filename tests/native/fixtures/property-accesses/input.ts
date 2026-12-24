// Accesses remember where they found a property. These are the ways that can go out of date.
type Any = any;

const read = (object: Any) => object.name;
const write = (object: Any, value: unknown) => {
  try {
    object.name = value;
    return Object.keys(object).join() + ":" + String(object.name);
  } catch (error) {
    return (error as Error).message;
  }
};

function chain(depth: number) {
  const all: Any[] = [{ name: "root" }];
  while (all.length < depth) all.push(Object.create(all[all.length - 1]));
  return all;
}

function inherited() {
  const all = chain(5);
  const last = all[4];
  const out = [read(last), read(last)];
  all[0].name = "changed";
  out.push(read(last));
  all[2].name = "nearer";
  out.push(read(last), read(all[1]));
  delete all[2].name;
  out.push(read(last));
  Object.defineProperty(all[1], "name", { get() { return "got by " + (this === last); }, configurable: true });
  out.push(read(last), read(last), read(all[2]));
  Object.setPrototypeOf(all[2], { name: "other" });
  out.push(read(last), read(all[1]));
  Object.setPrototypeOf(last, null);
  out.push(read(last));
  last.name = "own";
  out.push(read(last));
  return out;
}

function missing() {
  const all = chain(3);
  delete all[0].name;
  const last = all[2];
  const out = [read(last), read(last), read({}), read([]), read(() => 0), read(5), read("text"), read(new Map())];
  (Object.prototype as Any).name = "everywhere";
  out.push(read(last), read({}), read([]), read(() => 0), read(5), read("text"), read(new Map()));
  delete (Object.prototype as Any).name;
  out.push(read(last), read({}), read([]), read(5));
  return out;
}

// More kinds of objects than an access remembers.
function many() {
  const kinds: Any[] = [
    { name: 1 }, { a: 0, name: 2 }, { b: 0, name: 3 }, { c: 0, name: 4 }, { d: 0, name: 5 }, { e: 0, name: 6 },
    Object.create({ name: 7 }), Object.create(null), { get name() { return 8; } }, class { static name = "nine"; },
    function ten() {}, new Error("x"), new Uint8Array(1),
  ];
  let text = "";
  for (let i = 0; i < 40; i++) text += read(kinds[(i * 7) % kinds.length]) + ",";
  return text;
}

function assignments() {
  const all = chain(3);
  const out = [write(Object.create(all[2]), 1), write(Object.create(all[2]), 2)];
  let set: unknown;
  Object.defineProperty(all[1], "name", {
    get() { return "got " + set; },
    set(value) { set = [value, this === all[1]].join(); },
    configurable: true,
  });
  out.push(write(Object.create(all[2]), 3), write(Object.create(all[2]), 4));
  Object.defineProperty(all[1], "name", { get() { return 1; }, configurable: true });
  out.push(write(Object.create(all[2]), 5));
  Object.defineProperty(all[1], "name", { value: "fixed", writable: false, configurable: true });
  out.push(write(Object.create(all[2]), 6));
  Object.defineProperty(all[1], "name", { value: "free", writable: true });
  out.push(write(Object.create(all[2]), 7));
  Object.freeze(all[1]);
  out.push(write(Object.create(all[2]), 8));
  const closed = Object.preventExtensions({ other: 1 });
  out.push(write({ other: 1 }, 9), write(closed, 10), write({ other: 1 }, 11));
  out.push(write(Object.freeze({ name: 1 }), 12), write({ name: 1 }, 13));
  // An assignment to a prototype hides what is further up.
  const parent = Object.create({ name: "far" });
  const child = Object.create(parent);
  out.push(read(child), write(parent, "near"), read(child));
  return out;
}

class Base {
  get size(): Any { return "base"; }
  set size(value: Any) { this.held = value; }
  held: Any = 0;
  who() { return "base"; }
}
class Derived extends Base {
  who() { return "derived " + super.who(); }
}

function classes() {
  const objects: Any[] = [new Base(), new Derived(), new (class extends Derived {})()];
  const out: Any[] = [];
  for (const object of objects) {
    object.size = object.size + "!";
    out.push(object.held, object.who());
  }
  Derived.prototype.who = () => "replaced";
  for (const object of objects) out.push(object.who());
  delete (Derived.prototype as Any).who;
  for (const object of objects) out.push(object.who());
  return out;
}

// Prototypes that go, and others that may take their place in memory.
function shortLived() {
  let text = "";
  for (let i = 0; i < 50; i++) {
    const child = Object.create(i % 3 ? { name: i } : { other: i });
    text += read(child) + ",";
    if (i % 5 === 0) text += write(child, -i) + ",";
  }
  return text;
}

export function main() {
  console.log(inherited());
  console.log(missing());
  console.log(many());
  console.log(assignments());
  console.log(classes());
  console.log(shortLived());
}
