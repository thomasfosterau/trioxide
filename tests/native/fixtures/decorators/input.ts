// ECMAScript decorators. Node can't run them: expected.txt agrees with what Babel and TypeScript
// compile them to, except for messages and where those two differ from the proposal.
type Context = {
  kind: string;
  name: string | symbol;
  static?: boolean;
  private?: boolean;
  access?: { has?(o: object): boolean; get?(o: object): unknown; set?(o: object, v: unknown): void };
  metadata: Record<PropertyKey, unknown>;
  addInitializer(f: () => void): void;
};

const log: string[] = [];
function flush(title: string) {
  console.log(`${title}:`);
  for (const line of log.splice(0)) console.log(`  ${line}`);
}

function trace(label: string) {
  log.push(`evaluate ${label}`);
  return (value: any, context: any): any => {
    log.push(`apply ${label} to ${context.kind} ${String(context.name)}`);
    context.addInitializer(function (this: any) {
      log.push(`initializer ${label} on ${typeof this === 'function' ? this.name : typeof this}`);
    });
    if (context.kind === 'field') {
      return function (this: unknown, initial: unknown) {
        log.push(`${label} sees ${String(initial)}`);
        return initial;
      };
    }
  };
}

function key(name: string) {
  log.push(`key ${name}`);
  return name;
}

function order() {
  @trace('class 1')
  @trace('class 2')
  class Order {
    @trace('instance field 1') @trace('instance field 2') [key('a')] = (log.push('a runs'), 1);
    @trace('static field') static [key('b')] = (log.push('b runs'), 2);
    @trace('instance method') [key('c')]() {}
    @trace('static method') static [key('d')]() {}
    @trace('accessor') accessor [key('e')] = (log.push('e runs'), 3);
    @trace('static accessor') static accessor f = (log.push('f runs'), 4);
    static {
      log.push('static block');
    }
    @trace('getter') get g() { return 1; }
    @trace('setter') set g(_: number) {}
    constructor() {
      log.push('constructor');
    }
  }
  flush('definition');
  new Order();
  flush('construction');
}

function bound(method: any, { name, addInitializer }: any) {
  addInitializer(function (this: any) {
    this[name] = this[name].bind(this);
  });
}

function twice(method: (...args: any[]) => number, _context: any) {
  return function (this: unknown, ...args: any[]) {
    return 2 * method.apply(this, args);
  };
}

const double = () => (initial: number) => initial * 2;
const plus = (n: number) => () => (initial: number) => initial + n;

function observed(target: any, context: any) {
  return {
    get(this: any) {
      log.push(`get ${String(context.name)}`);
      return target.get.call(this);
    },
    set(this: any, value: unknown) {
      log.push(`set ${String(context.name)} to ${value}`);
      target.set.call(this, value);
    },
    init(value: number) {
      return value + 100;
    },
  };
}

function replacement() {
  class Counter {
    @double @plus(1) count = 5;
    @observed accessor level = 1;
    @twice total(n: number) { return this.count + n; }
    @bound self() { return this.count; }
    @twice static make(n: number) { return n; }
    #secret = 7;
    @twice #hidden(n: number) { return this.#secret + n; }
    @twice static #helper() { return 21; }
    @(get => function (this: any) { return get.call(this) + 1; }) get size() { return 9; }
    @((set: any) => function (this: any, v: number) { set.call(this, v * 10); }) set size(v: number) {
      this.count = v;
    }
    reveal() { return [this.#hidden(1), Counter.#helper()]; }
  }
  const counter = new Counter();
  const { self } = counter;
  console.log(counter.count, counter.total(3), self(), Counter.make(4), counter.reveal(), counter.size);
  counter.size = 3;
  counter.level = 2;
  console.log(counter.count, counter.level);
  console.log(Object.getOwnPropertyDescriptor(Counter.prototype, 'total')?.enumerable);
  flush('observed');
}

function access() {
  const contexts: Context[] = [];
  const keep = (_: unknown, context: any) => void contexts.push(context);
  class Box {
    @keep field = 1;
    @keep #private = 2;
    @keep accessor both = 3;
    @keep accessor #storage = 4;
    @keep static shared = 5;
    @keep method() { return 6; }
    @keep #method() { return 7; }
    @keep get getter() { return 8; }
    @keep set setter(value: number) { this.field = value; }
    @keep static #count = 9;
    @keep [Symbol.for('symbol')] = 10;
    touch() { this.#storage += 1; return [this.#storage, this.#method(), Box.#count, this.#private]; }
  }
  const box = new Box();
  for (const { kind, name, access, ...rest } of contexts) {
    const target = rest.static ? Box : box;
    const value = access?.get?.(target);
    if (kind === 'field' || kind === 'accessor') access?.set?.(target, (value as number) * 10);
    console.log(
      kind,
      name,
      rest.static,
      rest.private,
      Object.keys(access ?? {}).join(),
      access?.has?.(target),
      access?.has?.({}),
      typeof value === 'function' ? 'function' : value,
      access?.get?.(target) === value,
    );
  }
  contexts.find((context) => context.kind === 'setter')?.access?.set?.(box, 11);
  console.log(box.field, box.touch());
  console.log(Object.keys(contexts[0]).sort().join());
}

const registry = new Map<string, unknown>();
function register(value: any, context: any) {
  registry.set(context.name, value);
  context.addInitializer(function (this: any) {
    log.push(`registered ${this.name} with ${this.version}`);
  });
}

function classes() {
  @register
  class First {
    static version = 'v1';
  }
  const Second = @register class {
    static version = 'v2';
  };
  const wrap = (Base: any, _: any) =>
    class Wrapped extends Base {
      wrapped = true;
      static extra = 'extra';
    };
  @wrap
  class Inner {
    static own: any = Inner;
    static #hidden = 'private';
    static #method() { return this.#hidden; }
    static read() { return this.#method(); }
    static self() { return Inner; }
    value = 1;
  }
  console.log(registry.get('First') === First, registry.get('Second') === Second);
  console.log(Inner.name, Object.keys(new Inner()), Inner.own === Inner, Inner.self() === Inner);
  console.log(Object.keys(Inner).join(), Inner.read());
  flush('classes');
}

const meta = (key: string, value: unknown) => (_: unknown, context: any) => {
  context.metadata[key] = value;
};

function metadata() {
  @meta('class', 'Base')
  class Base {
    @meta('field', 1) x = 1;
  }
  class Derived extends Base {
    @meta('method', 2) y() {}
  }
  class Plain extends Derived {}
  const of = (c: any) => c[Symbol.metadata as any];
  console.log(of(Base), of(Derived), of(Derived).field, Object.getPrototypeOf(of(Derived)) === of(Base));
  console.log(of(Plain) === of(Derived), of(class {}), Object.getPrototypeOf(of(Base)));
}

class Decorators {
  prefix = 'member';
  mark(_: unknown, context: any) {
    log.push(`${this.prefix} ${String(context.name)}`);
  }
}

function errors() {
  const attempt = (run: () => void) => {
    try {
      run();
    } catch (error) {
      console.log((error as Error).name, (error as Error).message);
    }
  };
  let late: any;
  attempt(() => {
    class A { @((_: any, c: any) => { late = c.addInitializer; }) m() {} }
    late(() => {});
    return A;
  });
  attempt(() => { class A { @((() => 1) as any) m() {} } });
  attempt(() => { class A { @((() => 1) as any) accessor m = 1; } });
  attempt(() => { class A { @((_: any, c: any) => c.addInitializer(1)) m() {} } });
  attempt(() => { @((() => ({})) as any) class A {} });
  attempt(() => {
    @((c: any) => { new c(); })
    class A { x = A; }
  });
  attempt(() => { class A { @((() => { throw new RangeError('thrown'); }) as any) m() {} } });
}

function captured() {
  const classes = [];
  for (let i = 0; i < 3; i++) {
    @((_: any, c: any) => c.addInitializer(function (this: any) { this.index = i; }))
    class Item {
      static index: number;
      @((_: any) => () => i * 10) scaled = 0;
    }
    classes.push(Item);
  }
  console.log(classes.map((c) => [c.index, new c().scaled]));
}

async function suspended() {
  const make = async (n: number) => (_: any) => (v: number) => v + n;
  class Late {
    @(await make(1)) one = 1;
    @(await make(2)) two = 2;
  }
  console.log(new Late());
}

export async function main() {
  order();
  replacement();
  access();
  classes();
  metadata();
  const decorators = new Decorators();
  class Marked {
    @decorators.mark first = 1;
    @(decorators['mark']) second() {}
  }
  new Marked();
  // Literals whose functions don't use `this` can be structs otherwise.
  const plain = { mark: (_: any, _context: any) => {}, count: 1 };
  class Plain {
    @plain.mark first = plain.count;
  }
  console.log(new Plain());
  flush('receivers');
  errors();
  captured();
  await suspended();
}
