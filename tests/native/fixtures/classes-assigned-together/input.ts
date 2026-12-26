// Constructors that give a new object several properties in a row, and what can make that anything
// else than adding them: setters, read-only properties, properties that are there already.
/* eslint-disable */
type Any = any;

const log: string[] = [];
const keep = (it: Any): Any => it;
const describe = (it: Any) =>
  `${Object.keys(it).join()} ${JSON.stringify(it)} ${JSON.stringify(Object.getOwnPropertyDescriptor(it, 'b'))}`;

class Plain {
  [key: string]: Any;
  constructor(a: Any, b: Any) {
    this.a = a;
    this.b = b;
    this.list = [a, { b }];
    this.read = () => this.a;
    this.nothing = undefined;
    this.not = !a;
    this.either = a ?? b;
  }
}

class Setter {
  [key: string]: Any;
  constructor(a: Any, b: Any) {
    this.a = a;
    this.b = b;
    this.c = 3;
  }
  set b(value: Any) {
    log.push(`set b to ${value} with ${Object.keys(this).join()}`);
    this.hidden = value;
  }
}

class Getter {
  [key: string]: Any;
  constructor(a: Any) {
    this.a = a;
    this.b = 2;
    this.c = 3;
  }
  get b() {
    return 'mine';
  }
}

class Twice {
  [key: string]: Any;
  constructor(a: Any) {
    this.a = a;
    this.b = 1;
    this.a = 'again';
    this.c = 2;
  }
}

class Field {
  [key: string]: Any;
  b = 'field';
  constructor(a: Any) {
    this.a = a;
    this.b = a;
    this.c = a;
  }
}

class Base {
  [key: string]: Any;
  constructor(a: Any) {
    this.a = a;
    this.b = 'base';
  }
}
class First extends Base {
  constructor(a: Any) {
    super(a);
    this.c = a;
    this.d = 'first';
  }
}
class Second extends Base {
  constructor(a: Any) {
    super(a);
    this.d = 'second';
    this.c = a;
  }
  set b(value: Any) {
    log.push(`second ${value}`);
  }
}
class Early extends Base {
  constructor(a: Any) {
    if (a < 0) {
      super(a);
    }
    this.c = 1;
    this.d = 2;
  }
}
class Failure extends Error {
  [key: string]: Any;
  constructor(a: Any) {
    super('failed');
    this.name = 'Failure';
    this.message = `changed ${a}`;
    this.code = a;
  }
}
class Named extends Error {
  [key: string]: Any;
  constructor(a: Any) {
    super('named');
    this.message = a;
    this.stack = 'my stack';
    this.code = 1;
  }
}
class Items extends Array {
  [key: string]: Any;
  constructor(a: Any) {
    super();
    this.length = 2;
    this.a = a;
    this.b = a;
  }
}
class Sealed {
  [key: string]: Any;
  constructor(a: Any) {
    Object.preventExtensions(this);
    this.a = a;
    this.b = a;
  }
}
class Returned {
  constructor() {
    return seen;
  }
}
class Shared extends (Returned as Any) {
  [key: string]: Any;
  constructor(a: Any) {
    super();
    this.a = a;
    this.b = a;
    this.c = a;
  }
}
const seen: Any = {};

function Old(this: Any, a: Any, b: Any) {
  this.a = a;
  this.b = b;
  this.c = null;
}
function assigned(this: Any) {
  this.a = 1;
  this.b = 2;
}

function attempt(run: () => Any) {
  try {
    return describe(run());
  } catch (error: Any) {
    return `${error.name}: ${error.message}`;
  }
}

export function main() {
  const kinds = keep([
    Plain, Setter, Getter, Twice, Field, Base, First, Second, Early, Failure, Named, Items, Sealed,
    Shared, Old,
  ]);
  for (let round = 0; round < 3; round++) {
    for (const Kind of kinds) {
      for (const a of [1, 'x', null]) {
        log.push(`${Kind.name}: ${attempt(() => new Kind(a, { round }))}`);
      }
    }
  }
  const plain = new (keep(Plain))(5, 6);
  log.push(plain.read(), plain.list.length);

  // The prototype gets a setter, and loses it again.
  for (let round = 0; round < 12; round++) {
    if (round % 4 === 2) {
      Object.defineProperty(Base.prototype, 'b', {
        configurable: true,
        set(value) {
          log.push(`late ${value}`);
          Object.defineProperty(this, 'b', { value, configurable: true });
        },
      });
    } else if (round % 4 === 3) {
      delete (Base.prototype as Any).b;
    }
    log.push(attempt(() => new (keep(Base))(round)));
  }
  Object.defineProperty(Old.prototype, 'b', { value: 1, writable: false });
  log.push(attempt(() => new (Old as Any)(1, 2)));
  Object.setPrototypeOf(Old.prototype, { set c(value: Any) { log.push(`c ${value}`); } });
  log.push(attempt(() => new (class extends (Old as Any) {})(1, 2)));

  // Not only new objects.
  const target: Any = { b: 0, z: 1 };
  assigned.call(target);
  assigned.call(target);
  log.push(describe(target), attempt(() => assigned.call(undefined)));
  const frozen = Object.freeze({ a: 0 });
  log.push(attempt(() => assigned.call(frozen)));
  const proxy = new Proxy({}, {
    set(on: Any, key, value) {
      log.push(`proxy ${String(key)}`);
      on[key] = value;
      return true;
    },
    defineProperty: () => false,
  });
  log.push(attempt(() => (assigned.call(proxy), proxy)));

  // Many classes with one constructor between them.
  const many = Array.from({ length: 12 }, (_, i) =>
    i % 5 === 4
      ? class extends Base { set a(value: Any) { log.push(`many ${i} ${value}`); } }
      : class extends Base {},
  );
  for (let i = 0; i < 40; i++) {
    log.push(describe(new many[i % many.length]!(i)));
  }

  // What the objects hold is freed or kept as before.
  let last: Any = null;
  for (let i = 0; i < 50_000; i++) {
    last = new (keep(Plain))(last === null || i % 10 === 0 ? i : last, last?.a);
    last.self = last;
  }
  let depth = 0;
  for (let it = last; typeof it === 'object' && it !== null; it = it.a) {
    depth++;
  }
  log.push(`${depth} deep`);
  return log.join('\n');
}
