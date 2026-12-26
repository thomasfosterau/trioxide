// Accesses that first see objects of one shape, and then many of another: the shape an object has
// at the end, or one that inherits a property that the first had itself. After enough of them the
// access expects the other shape first, and has to notice all that changes later.

const log: unknown[] = [];
// Unknown to the compiler, so that these stay ordinary objects.
const parse = (text: string): any => JSON.parse(text);

const position = (it: any) => it.pos;
const move = (it: any, to: unknown) => {
  it.pos = to;
};
const call = (it: any) => it.name();
const field = (it: any) => it.shared;
const nested = (it: any) => it.options.shared;

function finalShapes() {
  const first = parse('{"pos": 1}');
  log.push(position(first));
  move(first, 2);
  const late = parse('{"pos": 3}');
  late.state = "later";
  let sum = 0;
  for (let i = 0; i < 100; i++) {
    move(late, i);
    sum += position(late);
  }
  log.push(sum, position(first), position(late));
  // Back and forth, so that they change places more than once.
  for (let i = 0; i < 200; i++) {
    const it = i % 70 < 35 ? first : late;
    move(it, position(it) + 1);
  }
  log.push(position(first), position(late));
  move(late, { text: "an object" });
  move(first, late);
  log.push(position(position(first)).text);

  Object.freeze(late);
  try {
    move(late, "frozen");
  } catch (error) {
    log.push((error as Error).name);
  }
  log.push(typeof position(late));
  Object.defineProperty(first, "pos", {
    get: () => "got",
    set: (value) => log.push(`set ${value}`),
    configurable: true,
  });
  move(first, 5);
  log.push(position(first));
  delete first.pos;
  log.push(position(first));
  move(first, 6);
  log.push(position(first), Object.keys(first).join());
}

function inheritedMethods() {
  const base = parse('{"shared": "base"}');
  base.name = function (this: any) {
    return `${this.pos} of base`;
  };
  const make = (pos: number) => {
    const it = Object.create(base);
    it.pos = pos;
    return it;
  };
  const own = { name: () => "own", shared: "own", pos: 0 };
  log.push(call(own), field(own), nested({ options: own }));
  const it = make(1);
  const last = () => log.push(call(it), field(it), nested({ options: it }));
  for (let i = 0; i < 100; i++) {
    call(it);
    field(it);
    nested({ options: it });
  }
  last();
  base.shared = "changed";
  base.name = () => "another";
  last();
  Object.defineProperty(base, "shared", { get: () => "from a getter", configurable: true });
  last();
  delete base.shared;
  last();
  Object.prototype.shared = "from Object.prototype";
  last();
  delete Object.prototype.shared;
  it.shared = "its own";
  it.name = () => "its own name";
  last();
  delete it.shared;
  delete it.name;
  last();
  Object.setPrototypeOf(it, { name: () => "of the new one", shared: "new" });
  last();
  Object.setPrototypeOf(it, null);
  log.push(field(it));
  try {
    call(it);
  } catch (error) {
    log.push((error as Error).name);
  }
}

function assignedThroughPrototypes() {
  const base = parse('{"pos": "of the prototype"}');
  const own = parse('{"pos": 1}');
  move(own, 2);
  for (let i = 0; i < 100; i++) {
    // Always adds a property, as the prototype's can be assigned.
    const it = Object.create(base);
    move(it, i);
    if (i === 99) log.push(position(it), base.pos, Object.keys(it).join());
  }
  Object.defineProperty(base, "pos", { set: (value) => log.push(`setter ${value}`) });
  const it = Object.create(base);
  move(it, "x");
  log.push(position(it), Object.keys(it).length);
}

declare global {
  interface Object {
    shared?: string;
  }
}

export function main() {
  finalShapes();
  inheritedMethods();
  assignedThroughPrototypes();
  for (const it of log) console.log(it);
}
