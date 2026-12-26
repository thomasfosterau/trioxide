// Instances whose fields have known values are made in one step, private ones too. What the
// program can see has to be the same as when each is defined on its own.

const order: string[] = [];

function made(name: string, value: unknown) {
  order.push(name);
  return value;
}

const Tree: any = class Tree {
  #children: any[] = [];
  #cleanup: any = void 0;
  #isRoot = false;
  label = 'tree';
  #parent: any;
  promise = void 0;
  items: any[] = [];
  constructor(parent?: any) {
    this.#parent = parent;
    this.#isRoot = !parent;
    if (parent) parent.#children.push(this);
  }
  #depth(): number {
    return this.#parent ? this.#parent.#depth() + 1 : 0;
  }
  get #size(): number {
    return this.#children.reduce((sum: number, child: any) => sum + child.#size, 1);
  }
  set #tag(value: string) {
    this.label = value;
  }
  describe() {
    this.#tag = `${this.label}!`;
    this.#cleanup ??= [];
    this.#cleanup.push(1);
    return [this.#depth(), this.#size, this.#isRoot, this.label, this.#cleanup.length].join();
  }
  lose() {
    try {
      (this as any).#depth = 1;
    } catch (error) {
      return (error as Error).name;
    }
    return 'assigned';
  }
  static has(value: any) {
    return #children in value && #depth in value && #size in value;
  }
  static read(value: any) {
    try {
      return value.#children.length;
    } catch (error) {
      return (error as Error).message;
    }
  }
};

// Something has to run in the middle, so the rest is defined after it.
const Mixed: any = class Mixed {
  first = 1;
  #second = [];
  third = made('third', this.first);
  #fourth = made('fourth', this.#second.length);
  fifth = Object.keys(this).join();
  get fourth() {
    return this.#fourth;
  }
};

const Child: any = class Child extends Mixed {
  #second = 'child';
  sixth = [];
  first = 6;
  both() {
    return [this.#second, (this as any).fourth, (this as any).first].join();
  }
};

// The same private field can't be added to an object twice.
const Same: any = class {
  constructor(value: any) {
    return value;
  }
};
const Stamp: any = class Stamp extends Same {
  #mark = 1;
  static read(value: any) {
    return value.#mark;
  }
};

const Twice: any = class Twice {
  same = 1;
  [String('same')] = 2;
  1 = 'index';
  '0' = [];
};

function local() {
  const kept = { text: 'kept' };
  const Local: any = class {
    #value: any[] = [];
    #read() {
      return kept.text + this.#value.length;
    }
    read() {
      this.#value.push(this);
      return this.#read();
    }
  };
  const instance = new Local();
  const read = Local.prototype.read;
  // Only the private elements refer to the class now.
  Object.setPrototypeOf(instance, null);
  return () => read.call(instance);
}

export function main() {
  const log: unknown[] = [];
  const root = new Tree();
  const one = new Tree(root);
  const two = new Tree(one);
  log.push(root.describe(), one.describe(), two.describe(), two.describe(), root.lose());
  log.push(Object.keys(root).join(), JSON.stringify(two), root.items === one.items);
  log.push(Tree.has(root), Tree.has({}), Tree.has(Object.create(root)), Tree.read(root), Tree.read({}));
  log.push(JSON.stringify(Object.getOwnPropertyDescriptors(one)));

  const mixed = new Mixed();
  log.push(JSON.stringify(mixed), mixed.fourth, order.join());
  const child = new Child();
  log.push(JSON.stringify(child), child.both(), child instanceof Mixed);

  const target = {};
  new Stamp(target);
  log.push(Stamp.read(target));
  try {
    new Stamp(target);
  } catch (error) {
    log.push((error as Error).name);
  }
  log.push(JSON.stringify(new Twice()), Object.keys(new Twice()).join());

  const reads = [local(), local()];
  // Enough garbage in cycles that the collector runs.
  let last: any;
  for (let i = 0; i < 30000; i++) {
    const a = new Tree();
    const b = new Tree(a);
    a.items.push(b);
    b.items.push(a, last);
    last = i % 100 ? b : undefined;
  }
  log.push(last.describe(), ...reads.map((read) => read()), ...reads.map((read) => read()));
  return log.map(String);
}
