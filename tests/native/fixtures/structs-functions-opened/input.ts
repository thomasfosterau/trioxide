// Functions without objects in object literals that code which takes any value gets: it sees them
// as function objects, which are the same whenever it looks. `Object(value)` is the same object, but
// the compiler loses track of what it is.

interface Atom {
  value: unknown;
  version: number;
  get(): unknown;
  update(next: unknown): boolean;
  set?: (next: unknown) => void;
  readers: number;
}

let updates = 0;

function createAtom(initial: unknown): Atom {
  const isComputed = typeof initial === "function";
  const atom: Atom = {
    value: isComputed ? undefined : initial,
    version: 0,
    get() {
      atom.readers += 1;
      return atom.value;
    },
    update(next) {
      this.version++;
      if (atom.value === next) return false;
      atom.value = next;
      updates++;
      return true;
    },
    readers: 0,
  };
  if (isComputed) {
    const compute = initial as () => unknown;
    atom.get = function () {
      atom.update(compute());
      return atom.value;
    };
  } else {
    atom.set = function (next) {
      if (atom.update(next)) atom.version += 10;
    };
  }
  return atom;
}

const known: Record<string, any>[] = [];

function register(atom: unknown): void {
  known.push(atom as Record<string, any>);
}

// Which of these a call runs isn't known.
const uses: ((value: any) => unknown)[] = [
  (it) => it.get(),
  (it) => Object.keys(it).join(),
  (it) => [it.get.name, it.get.length, it.update.name, it.update.length, typeof it.set].join(),
  (it) => it.get === it.get && it.update === it.update && it.get !== it.update,
  (it) => it.set?.("from outside"),
  (it) => ("set" in it ? it.set.name + it.set.length : "no set"),
  (it) => JSON.stringify(it),
  (it) => it.update.call(it, "called") + " " + it.version,
];

function atoms(): void {
  const plain = createAtom("first");
  const computed = createAtom(() => `${plain.get()}!`);
  register(plain);
  register(computed);
  plain.update("second");
  console.log(plain.get(), computed.get(), plain.version, computed.version);
  for (const use of uses) {
    console.log(use(Object(plain)), use(Object(computed)));
  }
  console.log(plain.value, plain.readers, computed.value, updates);
}

// The object is already known to other code when it gets its last property.
interface Late {
  id: number;
  done?: () => string;
}

const lates: ((value: any) => unknown)[] = [
  (it) => Object.keys(it).join(),
  (it) => (it.added = it.id),
  (it) => it.done?.(),
];

function late(id: number): Late {
  const it: Late = { id };
  const before = lates[0](Object(it));
  lates[1](Object(it));
  if (id > 1) it.done = () => `done ${it.id}`;
  console.log(before, lates[0](Object(it)), it.done?.(), lates[2](Object(it)));
  return it;
}

// Properties that code gives such a function stay.
interface Task {
  run: (by: number) => number;
  total: number;
}

function task(): Task {
  const it: Task = {
    total: 0,
    run: (by) => {
      it.total += by;
      return it.total;
    },
  };
  return it;
}

const marks: ((value: any, step: number) => unknown)[] = [
  (it, step) => {
    if (step === 0) it.run.mark = "marked";
    return it.run.mark;
  },
  (it, step) => [1, 2, 3].map(it.run).join() + step,
  (it, step) => new WeakMap([[it.run, step]]).get(it.run),
  (it, step) => it.run.bind(null, step)(),
  (it) => {
    try {
      return new it.run(1);
    } catch (error) {
      return error instanceof TypeError;
    }
  },
];

function tasks(): void {
  const it = task();
  it.run(1);
  for (const mark of marks) {
    console.log(mark(Object(it), 0), mark(Object(it), 1), it.run(1), it.total);
  }
}

// `this` in a function is what code calls it on.
interface Effect {
  flags: number;
  stop(): void;
  notify(): number;
}

function effect(): Effect {
  return {
    flags: 6,
    stop() {
      this.flags = 0;
    },
    notify() {
      return this.flags * 2;
    },
  };
}

const effects: ((value: any) => unknown)[] = [
  (it) => it.notify(),
  (it) => (it.stop(), it.flags),
  (it) => {
    const { notify } = it;
    try {
      return notify();
    } catch (error) {
      return error instanceof TypeError;
    }
  },
];

function stops(): void {
  const it = effect();
  console.log(it.notify(), it.flags);
  for (const use of effects) console.log(use(Object(it)), it.flags, it.notify());
}

// Only code that isn't known passes something else than a Number.
interface Scale {
  factor: number;
  by: (it: any) => number;
}

function scales(): void {
  const it: Scale = { factor: 2, by: (value) => value * it.factor };
  const all: ((scale: any) => unknown)[] = [(scale) => scale.by("21"), (scale) => scale.by()];
  console.log(it.by(3), all.map((use) => use(Object(it))).join());
}

export function main(): void {
  atoms();
  late(1);
  late(2);
  tasks();
  stops();
  scales();
}
