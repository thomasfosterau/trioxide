// Questions about objects that need no list, String or call for the answer.
function count(value: any): number | string {
  try {
    return Object.keys(value).length;
  } catch (error) {
    return String(error);
  }
}

function isEmpty(value: any): boolean {
  return Object.keys(value).length === 0;
}

function kind(value: any): string {
  let text = '';
  if (Object.prototype.toString.call(value) === '[object Object]') text += 'object ';
  if (Object.prototype.toString.call(value) === '[object Array]') text += 'array ';
  if (Object.prototype.toString.call(value) == '[object Date]') text += 'date ';
  if ('[object Function]' === Object.prototype.toString.call(value)) text += 'function ';
  if (Object.prototype.toString.call(value) !== '[object Null]') text += 'not null ';
  if (Object.prototype.toString.call(value) === '[object Undefined]') text += 'undefined ';
  if (Object.prototype.toString.call(value) === '[object Own]') text += 'own ';
  if (Object.prototype.toString.call(value) === '[object Größe]') text += 'größe ';
  if (Object.prototype.toString.call(value) === '[object ]') text += 'empty ';
  if (Object.prototype.toString.call(value) === '[object') text += 'never ';
  return text + Object.prototype.toString.call(value);
}

function has(value: any, key: any): unknown {
  try {
    return value.hasOwnProperty(key);
  } catch (error) {
    return String(error);
  }
}

function hasName(value: any): unknown {
  return value.hasOwnProperty('name');
}

class Base {
  name = 'base';
  #secret = 1;
  get size(): number {
    return this.#secret;
  }
}

class Derived extends Base {
  more = 2;
  [Symbol.toStringTag] = 'Own';
}

// As libraries tell objects that a literal made.
function isPlain(value: any): boolean {
  if (Object.prototype.toString.call(value) !== '[object Object]') return false;
  const made = value.constructor;
  if (typeof made !== 'function') return made === undefined;
  const from = made.prototype;
  if (Object.prototype.toString.call(from) !== '[object Object]') return false;
  return from.hasOwnProperty('isPrototypeOf');
}

function values(): [string, any][] {
  const hidden = {
    a: 1,
    get c() {
      return 3;
    },
  };
  const holes = [1, , 3];
  const named: any = [1, 2];
  named.name = 'x';
  const sparse: any[] = [];
  sparse[100000] = 1;
  const bare = Object.create(null);
  bare.name = 1;
  const many: any = {};
  for (let i = 0; i < 40; i++) many[`key${i}`] = i;
  const deleted: any = { a: 1, b: 2, name: 3 };
  delete deleted.b;
  return [
    ['empty', {}],
    ['plain', { name: 1, b: 2 }],
    ['indices', { 2: 'a', 1: 'b', x: 'c', [Symbol('s')]: 1 }],
    ['symbol', { [Symbol.iterator]: 1 }],
    ['tagged', { [Symbol.toStringTag]: 'Größe' }],
    ['tag that is no text', { [Symbol.toStringTag]: 5 }],
    ['empty tag', { [Symbol.toStringTag]: '' }],
    ['hidden', hidden],
    ['holes', holes],
    ['named array', named],
    ['sparse', sparse],
    ['bare', bare],
    ['many', many],
    ['deleted', deleted],
    ['frozen', Object.freeze({ name: 1 })],
    ['inherits', Object.create({ name: 1 })],
    ['base', new Base()],
    ['derived', new Derived()],
    ['text', 'name'],
    ['object of a text', new String('ab')],
    ['number', 5],
    ['boolean', new Boolean(false)],
    ['function', function name() {}],
    ['arrow', () => 1],
    ['class', Base],
    ['date', new Date(0)],
    ['pattern', /a/g],
    ['error', new TypeError('x')],
    ['map', new Map([[1, 2]])],
    ['bytes', new Uint8Array(3)],
    ['promise', Promise.resolve(1)],
    ['bigint', 1n],
    ['proxy of an array', new Proxy([1, 2], {})],
  ];
}

function own(): string {
  const log: string[] = [];
  const key = {
    toString() {
      log.push('key');
      return 'name';
    },
  };
  const proxy = new Proxy({ name: 1, b: 2 } as any, {
    ownKeys() {
      log.push('ownKeys');
      return ['name', 'b'];
    },
    getOwnPropertyDescriptor(target, name) {
      log.push(`descriptor ${String(name)}`);
      return { value: target[name], enumerable: name === 'b', configurable: true, writable: true };
    },
    get(target, name) {
      log.push(`get ${String(name)}`);
      return target[name];
    },
  });
  log.push(String(count(proxy)), String(has(proxy, key)), kind(proxy));
  const replaced = { name: 1, hasOwnProperty: (name: string) => `mine ${name}` };
  const inherits = Object.create(replaced);
  log.push(String(has(replaced, 'x')), String(has(inherits, 'y')), String(hasName(replaced)));
  log.push(String(has({ name: 1 }, key)), String(has({ 1: 1 }, 1)), String(has([5], 0)));
  log.push(String(has({ hasOwnProperty: 1 }, 'x')), String(has({}, Symbol('none'))));
  log.push(String(has(null, 'x')), String(has(undefined, 'x')), String(has({ undefined: 1 }, undefined)));
  return log.join('; ');
}

export function main(): void {
  for (let round = 0; round < 2; round++) {
    for (const [name, value] of values()) {
      const text = kind(value);
      console.log(name, count(value), isEmpty(value), isPlain(value), text, has(value, 'name'), has(value, '0'));
    }
  }
  console.log(kind(null), kind(undefined), count(null), count(undefined));
  console.log(own());
  const keys: Record<string, number> = { a: 1 };
  keys['b' + keys.a] = 2;
  console.log(Object.keys(keys).length + 1, Object.keys(new Base()).length / 2);
  const revoked = Proxy.revocable([], {});
  revoked.revoke();
  try {
    console.log(kind(revoked.proxy));
  } catch (error) {
    console.log(error instanceof TypeError);
  }
}
